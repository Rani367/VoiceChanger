//! macOS. The same functions as in windows.rs.

use super::{
    Folders, Look, NAME, Outlet, Page, Window, native,
    setup::{Step, Stop, System},
    tray::QUIT,
};
use block2::RcBlock;
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{NSApplicationWillFinishLaunchingNotification, NSColor, NSColorSpace, NSWorkspace};
use objc2_core_audio::*;
use objc2_core_foundation::{CFRetained, CFString};
use objc2_foundation::{
    NSActivityOptions, NSAppleEventDescriptor, NSAppleEventManager, NSBundle, NSDictionary, NSNotificationCenter, NSProcessInfo, NSString, NSURL, ns_string,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::{
    ffi::c_void,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::NonNull,
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime},
};
use tray_icon::menu::{
    Menu, MenuItem, PredefinedMenuItem, Submenu,
    accelerator::{Accelerator, CMD_OR_CTRL, Code},
};
use vc_audio::{Backend, Direction};
use vc_core::{Fact, Permission};

// ---- start ---------------------------------------------------------------------------------------

const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const CORE: u32 = code(b"aevt");
const DIRECT: u32 = code(b"----");

struct Listener {
    out: Arc<Outlet>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Listener does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "VcAppleEvents"]
    #[ivars = Listener]
    struct AppleEvents;

    impl AppleEvents {
        /// Files were opened with the app or dropped on its icon.
        #[unsafe(method(open:reply:))]
        fn open(&self, e: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            let list = e.paramDescriptorForKeyword(DIRECT);
            let items = list.iter().flat_map(|l| (1..=l.numberOfItems()).filter_map(|i| l.descriptorAtIndex(i)));
            let files = items.filter_map(|d| Some(PathBuf::from(d.fileURLValue()?.path()?.to_string())));
            native::opened(&self.ivars().out, files.filter(|f| f.is_file()).collect());
        }
        /// A click on the icon in the Dock while the app runs.
        #[unsafe(method(reopen:reply:))]
        fn reopen(&self, _: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            self.ivars().out.window(Window::Show);
        }
        /// Quit in the Dock, and logging out. AppKit would end the process at once; this way the voice
        /// fades out and everything is saved.
        #[unsafe(method(quit:reply:))]
        fn quit(&self, _: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            self.ivars().out.window(Window::Quit);
        }
    }
);

/// Before the event loop: files that start the app arrive while it is still starting.
pub fn prepare(out: &Arc<Outlet>, _: &Folders) {
    let events = AppleEvents::alloc().set_ivars(Listener { out: out.clone() });
    // SAFETY: plain NSObject initialiser.
    let events: Retained<AppleEvents> = unsafe { msg_send![super(events), init] };
    let install = RcBlock::new(move |_| {
        let m = NSAppleEventManager::sharedAppleEventManager();
        for (handler, id) in [(sel!(open:reply:), b"odoc"), (sel!(reopen:reply:), b"rapp"), (sel!(quit:reply:), b"quit")] {
            // SAFETY: the methods exist and take two descriptors. The block, which lives as long as the
            // app, keeps `events` alive; the manager does not.
            unsafe { m.setEventHandler_andSelector_forEventClass_andEventID(&events, handler, CORE, code(id)) };
        }
    });
    // SAFETY: called on the main thread, where the notification is posted. AppKit has set its own
    // handlers by then, so ours replace them.
    let token = unsafe { NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSApplicationWillFinishLaunchingNotification), None, None, &install) };
    std::mem::forget(token);
}

/// Whether macOS opens the app because the user logged in. Only known while it is starting.
pub fn started_at_login() -> bool {
    let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent();
    event.is_some_and(|e| e.eventID() == code(b"oapp") && e.paramDescriptorForKeyword(code(b"prdt")).is_some_and(|p| p.enumCodeValue() == code(b"lgit")))
}

pub type MainMenu = Option<Menu>;

/// The menu at the top of the screen. The one that winit makes would end the process on "Quit".
pub fn main_menu() -> MainMenu {
    let build = || -> Result<Menu, tray_icon::menu::Error> {
        let line = PredefinedMenuItem::separator;
        let quit = MenuItem::with_id(QUIT, format!("Quit {NAME}"), true, Some(Accelerator::new(CMD_OR_CTRL, Code::KeyQ)));
        let app = Submenu::with_items(NAME, true, &[
            &PredefinedMenuItem::about(Some(&format!("About {NAME}")), None), &line(), &PredefinedMenuItem::hide(Some(&format!("Hide {NAME}"))),
            &PredefinedMenuItem::hide_others(None), &PredefinedMenuItem::show_all(None), &line(), &quit,
        ])?;
        // AppKit adds "Full Screen" by itself.
        let window = Submenu::with_items("Window", true, &[&PredefinedMenuItem::minimize(None), &PredefinedMenuItem::zoom(None), &line(), &PredefinedMenuItem::close_window(None)])?;
        let menu = Menu::with_items(&[&app, &window])?;
        menu.init_for_nsapp();
        window.set_as_windows_menu_for_nsapp();
        Ok(menu)
    };
    build().inspect_err(|e| log::warn!("no main menu: {e}")).ok()
}

/// macOS lets an app come to the front when the user opened it.
pub fn allow_front(_pid: u32) {}

// ---- the system ----------------------------------------------------------------------------------

pub fn version() -> String {
    let v = NSProcessInfo::processInfo().operatingSystemVersionString();
    format!("macOS {}, {}", v.to_string().trim_start_matches("Version "), std::env::consts::ARCH)
}

/// Low Power Mode. It makes the matrix unit almost half as fast.
pub fn saves_power() -> bool {
    NSProcessInfo::processInfo().isLowPowerModeEnabled()
}

pub fn look() -> Look {
    let accent = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace());
    let byte = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    Look {
        reduced_motion: NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
        accent: accent.map(|c| [byte(c.redComponent()), byte(c.greenComponent()), byte(c.blueComponent())]),
    }
}

/// Pictures in the menu bar are 18 points high.
pub fn tray_pixels() -> u32 {
    36
}

pub fn page(p: Page) -> &'static str {
    match p {
        Page::Microphone => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        Page::Sound => "x-apple.systempreferences:com.apple.Sound-Settings.extension",
        Page::Login => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
        Page::Cable => super::cable::PAGE,
    }
}

/// Shows the system's own question with its countdown, so nothing is lost by accident.
pub fn restart_computer() -> Result<(), String> {
    let done = Command::new("/usr/bin/osascript").args(["-e", "tell application \"loginwindow\" to «event aevtrrst»"]).output();
    if done.is_ok_and(|o| o.status.success()) { Ok(()) } else { Err("Choose Restart in the Apple menu.".into()) }
}

/// Reports that macOS wrote about crashes of this app.
pub fn crash_reports() -> Vec<(SystemTime, PathBuf)> {
    const PROGRAM: &str = super::setting(super::ENV, "PROGRAM");
    let folder = dirs::home_dir().unwrap_or_default().join("Library/Logs/DiagnosticReports");
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    let ours = files.filter(|p| p.extension().is_some_and(|e| e == "ips") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{PROGRAM}-"))));
    ours.filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p))).collect()
}

/// Keeps App Nap and slowed timers away for as long as it lives. The screen may still sleep.
pub struct FullSpeed(Retained<ProtocolObject<dyn NSObjectProtocol>>);
impl FullSpeed {
    pub fn begin() -> Self {
        let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical;
        Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, ns_string!("Changing the voice live")))
    }
}
impl Drop for FullSpeed {
    fn drop(&mut self) {
        // SAFETY: the token came from the call above and is ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) }
    }
}

/// Prepares a thread of the voice engine, for [`vc_voice::runtime::Runtime::open`]: a high priority that does
/// not sink while the thread works, right below the audio threads, and no slow arithmetic of very small numbers.
///
/// Measured on an M5 beside eight busy threads, for blocks of 80 ms: the slowest hundredth took 38 to 57 ms, against
/// 81 to 117 ms at user-interactive quality of service, where macOS lowers whoever computes much. Real-time threads
/// are no faster, and the system suspends them for seconds when they overrun.
pub fn compute_thread() {
    // SAFETY: affects only this thread; each structure matches its flavour and count.
    unsafe {
        // For the case that the rest is refused.
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
        let me = libc::pthread_mach_thread_np(libc::pthread_self());
        let mut steady = libc::thread_extended_policy_data_t { timeshare: 0 };
        let mut high = libc::thread_precedence_policy_data_t { importance: 32 };
        let kept = libc::thread_policy_set(me, libc::THREAD_EXTENDED_POLICY as _, (&raw mut steady).cast(), libc::THREAD_EXTENDED_POLICY_COUNT) == 0
            && libc::thread_policy_set(me, libc::THREAD_PRECEDENCE_POLICY as _, (&raw mut high).cast(), libc::THREAD_PRECEDENCE_POLICY_COUNT) == 0;
        if !kept {
            log::warn!("the system refused a steady priority for the voice engine");
        }
    }
    vc_audio::common::flush_tiny_numbers();
}

/// Ends the program, after everything has been saved. The usual end lets every library clean up first, and the one that runs
/// the voices crashes then if a thread is still in the middle of loading or computing.
pub fn leave(code: i32) -> ! {
    let _ = std::io::Write::flush(&mut std::io::stdout());
    // SAFETY: ends this program and nothing else.
    unsafe { libc::_exit(code) }
}

// ---- open at login -------------------------------------------------------------------------------

pub fn opens_at_login() -> bool {
    // SAFETY: plain calls.
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

pub fn open_at_login(on: bool, app: &Path) -> Result<(), String> {
    if app.extension().is_none_or(|e| e != "app") {
        return Err("Only the installed app can open at login.".into());
    }
    // SAFETY: plain calls.
    unsafe {
        let me = SMAppService::mainAppService();
        let done = if on { me.registerAndReturnError() } else { me.unregisterAndReturnError() };
        match me.status() {
            // The user has switched it off in System Settings, and only they can switch it on again.
            SMAppServiceStatus::RequiresApproval if on => Err("Allow it in System Settings, under Login Items.".into()),
            SMAppServiceStatus::Enabled if on => Ok(()),
            SMAppServiceStatus::Enabled => Err("macOS did not change it. Try it in System Settings, under Login Items.".into()),
            _ if !on => Ok(()),
            _ => {
                log::warn!("login item: {done:?}");
                Err("macOS did not change it. Try it in System Settings, under Login Items.".into())
            }
        }
    }
}

// ---- microphone permission -----------------------------------------------------------------------

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: &'static NSString;
}

fn capture_device() -> Option<&'static AnyClass> {
    AnyClass::get(c"AVCaptureDevice")
}

/// macOS ends programs that ask for the microphone without a reason in their Info.plist. A program
/// started with cargo has none; there the terminal is asked when sound is first wanted.
fn may_ask() -> bool {
    static YES: OnceLock<bool> = OnceLock::new();
    *YES.get_or_init(|| NSBundle::mainBundle().objectForInfoDictionaryKey(ns_string!("NSMicrophoneUsageDescription")).is_some())
}

pub fn microphone() -> Permission {
    let Some(class) = capture_device().filter(|_| may_ask()) else { return Permission::Unknown };
    // SAFETY: a class method that takes a string constant and returns an NSInteger, on any thread.
    let status: isize = unsafe { msg_send![class, authorizationStatusForMediaType: AVMediaTypeAudio] };
    match status {
        0 => Permission::NotAsked,
        // Restricted by a profile, or denied by the user.
        1 | 2 => Permission::Denied,
        3 => Permission::Granted,
        _ => Permission::Unknown,
    }
}

pub fn ask_microphone(out: Arc<Outlet>) {
    let Some(class) = capture_device().filter(|_| may_ask()) else { return out.tell(Fact::Microphone(Permission::Unknown)) };
    let answer = RcBlock::new(move |yes: Bool| out.tell(Fact::Microphone(if yes.as_bool() { Permission::Granted } else { Permission::Denied })));
    // SAFETY: a class method that takes a string constant and copies the block, which may run anywhere.
    unsafe { msg_send![class, requestAccessForMediaType: AVMediaTypeAudio, completionHandler: &*answer] }
}

// ---- who listens ---------------------------------------------------------------------------------

/// The numbers behind a property, or none if it does not exist.
fn numbers(object: AudioObjectID, selector: u32, scope: u32) -> Vec<u32> {
    let mut address = AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain };
    let mut size = 0;
    // SAFETY: plain out-parameters that match the call.
    unsafe {
        if AudioObjectGetPropertyDataSize(object, NonNull::from(&mut address), 0, std::ptr::null(), NonNull::from(&mut size)) != 0 {
            return Vec::new();
        }
        let mut data = vec![0u32; size as usize / 4];
        let room = NonNull::new(data.as_mut_ptr().cast::<c_void>());
        let Some(room) = room.filter(|_| !data.is_empty()) else { return data };
        if AudioObjectGetPropertyData(object, NonNull::from(&mut address), 0, std::ptr::null(), NonNull::from(&mut size), room) != 0 {
            return Vec::new();
        }
        data.truncate(size as usize / 4);
        data
    }
}

fn device_of(uid: &str) -> Option<AudioObjectID> {
    let uid = CFString::from_str(uid);
    let name: *const CFString = CFRetained::as_ptr(&uid).as_ptr();
    let mut address = AudioObjectPropertyAddress { mSelector: kAudioHardwarePropertyTranslateUIDToDevice, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain };
    let (mut id, mut size) = (kAudioObjectUnknown, 4);
    // SAFETY: the qualifier is a pointer to a string that lives until the end of the call.
    let ok = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID, NonNull::from(&mut address), size_of_val(&name) as u32, (&raw const name).cast(), NonNull::from(&mut size),
            NonNull::from(&mut id).cast(),
        )
    } == 0;
    (ok && id != kAudioObjectUnknown).then_some(id)
}

/// The apps that take sound from this microphone, without us. `None`: there is no such microphone.
pub fn listeners(uid: &str) -> Option<Vec<String>> {
    let (mic, global) = (device_of(uid)?, kAudioObjectPropertyScopeGlobal);
    if !numbers(mic, kAudioDevicePropertyDeviceIsRunningSomewhere, global).contains(&1) {
        return Some(Vec::new());
    }
    let processes = numbers(kAudioObjectSystemObject as AudioObjectID, kAudioHardwarePropertyProcessObjectList, global);
    let mut names: Vec<String> = Vec::new();
    for p in processes {
        let pid = numbers(p, kAudioProcessPropertyPID, global).first().copied().unwrap_or(0);
        let listens = numbers(p, kAudioProcessPropertyIsRunningInput, global).contains(&1) && numbers(p, kAudioProcessPropertyDevices, kAudioObjectPropertyScopeInput).contains(&mic);
        if listens && pid != std::process::id() {
            let name = app_of(&program_of(pid)).unwrap_or_else(|| "Another app".into());
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    // Somebody listens, and the system does not say who.
    if names.is_empty() {
        names.push("Another app".into());
    }
    Some(names)
}

fn program_of(pid: u32) -> PathBuf {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the size belongs to the buffer.
    let n = unsafe { libc::proc_pidpath(pid as i32, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    buffer.truncate(n.max(0) as usize);
    PathBuf::from(std::ffi::OsStr::from_bytes(&buffer))
}

/// The name people know: a call may be handled by a helper deep inside the app.
fn app_of(program: &Path) -> Option<String> {
    let app = program.iter().map(Path::new).find(|p| p.extension().is_some_and(|e| e == "app"));
    app.unwrap_or(program).file_stem().map(|n| n.to_string_lossy().into_owned())
}

// ---- the virtual microphone ----------------------------------------------------------------------

const INSTALL: &str = include_str!("driver_install.sh");
const REMOVE: &str = include_str!("driver_remove.sh");
const RESTART: &str = "/usr/bin/killall coreaudiod";
const INSTALLED: &str = "/Library/Audio/Plug-Ins/HAL/VoiceChangerMic.driver";

pub struct Installer {
    pub backend: Arc<dyn Backend>,
    pub driver: Option<PathBuf>,
    /// Only Windows needs a package from somebody else.
    #[expect(dead_code)]
    pub package: Option<PathBuf>,
}

/// One argument of a shell command, whatever it contains.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Runs a shell script. With `reason`, macOS shows its password panel with that sentence and runs the
/// script as administrator.
fn run(script: &str, reason: Option<&str>) -> Result<(), i32> {
    // Script and sentence travel as arguments, so nothing in them can become AppleScript.
    let how = if reason.is_some() { "with prompt (item 2 of argv) with administrator privileges" } else { "" };
    let mut c = Command::new("/usr/bin/osascript");
    c.args(["-e", "on run argv", "-e", &format!("do shell script (item 1 of argv) {how}"), "-e", "end run", "--", script, reason.unwrap_or("")]);
    let out = c.output().map_err(|e| e.raw_os_error().unwrap_or(-1))?;
    if out.status.success() { Ok(()) } else { Err(error_number(&String::from_utf8_lossy(&out.stderr))) }
}

/// The number at the end, which is the same in every language: `... User cancelled. (-128)`.
fn error_number(text: &str) -> i32 {
    let number = || text.trim_end().strip_suffix(')')?.rsplit_once('(')?.1.parse().ok();
    number().unwrap_or(-1)
}

fn stopped(code: i32) -> Stop {
    match code {
        -128 => Stop::Cancelled,
        65 => Stop::Failed("Something else has the place of our microphone in the system folder for sound. It was left alone.".into()),
        66 => Stop::Failed("The microphone in this copy of the app is damaged. Install the app again.".into()),
        n => Stop::Failed(format!("macOS did not allow it (error {n}). Your account may not be an administrator.")),
    }
}

/// `CFBundleVersion` of a driver.
fn driver_version(bundle: &Path) -> Option<u32> {
    let file = NSURL::fileURLWithPath(&NSString::from_str(&bundle.join("Contents/Info.plist").to_string_lossy()));
    // SAFETY: a property list has strings for keys, and the value is checked.
    let info = unsafe { NSDictionary::<NSString, AnyObject>::dictionaryWithContentsOfURL_error(&file) }.ok()?;
    info.objectForKey(ns_string!("CFBundleVersion"))?.downcast::<NSString>().ok()?.to_string().parse().ok()
}

impl System for Installer {
    fn install(&mut self, step: &mut dyn FnMut(Step)) -> Result<(), Stop> {
        let Some(src) = &self.driver else { return Err(Stop::Failed("This copy of the app does not contain the microphone. Use the app that you installed.".into())) };
        step(Step::YourTurn);
        let script = format!("root=''\nsrc={}\n{INSTALL}", quoted(&src.to_string_lossy()));
        run(&script, Some(&format!("{NAME} wants to add its microphone."))).map_err(stopped)
    }
    fn remove(&mut self) -> Result<(), Stop> {
        run(&format!("root=''\n{REMOVE}"), Some(&format!("{NAME} wants to remove its microphone."))).map_err(stopped)
    }
    fn restart_audio(&mut self) -> Result<(), Stop> {
        run(RESTART, Some(&format!("{NAME} wants to restart the sound of your Mac."))).map_err(stopped)
    }
    fn present(&mut self) -> bool {
        self.backend.cables().is_ok_and(|c| c.iter().any(|c| c.known))
    }
    fn defaults(&mut self) -> [Option<String>; 2] {
        let name = |d| self.backend.default_device(d).ok().flatten().and_then(|uid| self.backend.device(&uid).ok()).map(|i| i.name);
        [name(Direction::Output), name(Direction::Input)]
    }
    fn driver(&mut self) -> Option<Fact> {
        let bundled = self.driver.as_deref().and_then(driver_version).unwrap_or(0);
        Some(Fact::Driver { installed: driver_version(Path::new(INSTALLED)), bundled })
    }
    fn wait(&mut self, d: Duration) {
        std::thread::sleep(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::folders::Temp;
    use std::fs;

    #[test]
    fn scripts_travel_unharmed() {
        // Nothing here is privileged: without a reason there is no password panel.
        assert_eq!(run("exit 65", None), Err(65));
        assert_eq!(run(&format!("test {} = {}", quoted("it's \"$HOME\" `x` \\"), quoted("it's \"$HOME\" `x` \\")), None), Ok(()));
        assert_eq!(error_number("0:12: execution error: Vom Benutzer abgebrochen. (-128)\n"), -128);
        assert_eq!(error_number("something else"), -1);
        assert_eq!(stopped(-128), Stop::Cancelled);
    }

    /// The scripts themselves, in a scratch folder instead of the system.
    #[test]
    fn driver_scripts() {
        let t = Temp::new("driver it's");
        let hal = t.0.join("Library/Audio/Plug-Ins/HAL");
        let (target, new) = (hal.join("VoiceChangerMic.driver"), hal.join("VoiceChangerMic.driver.new"));
        let src = t.0.join("app/VoiceChangerMic.driver");
        let make = |id: &str, version: u32| {
            let _ = fs::remove_dir_all(&src);
            fs::create_dir_all(src.join("Contents/MacOS")).unwrap();
            let plist = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>VoiceChangerMic</string>\
                 <key>CFBundleIdentifier</key><string>{id}</string><key>CFBundlePackageType</key><string>BNDL</string><key>CFBundleVersion</key><string>{version}</string></dict></plist>"
            );
            fs::write(src.join("Contents/Info.plist"), plist).unwrap();
            fs::copy("/usr/bin/true", src.join("Contents/MacOS/VoiceChangerMic")).unwrap();
            assert!(Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(&src).output().unwrap().status.success());
        };
        let root = quoted(&t.0.to_string_lossy());
        let install = || run(&format!("root={root}\nsrc={}\n{INSTALL}", quoted(&src.to_string_lossy())), None);
        let remove = || run(&format!("root={root}\n{REMOVE}"), None);
        let ours = "dev.voicechanger.audio.driver";

        assert_eq!(remove(), Ok(()), "nothing there");
        make(ours, 1);
        assert_eq!((install(), driver_version(&target)), (Ok(()), Some(1)));
        // What an interrupted installation leaves behind does not matter.
        fs::create_dir_all(new.join("Contents")).unwrap();
        fs::copy(src.join("Contents/Info.plist"), new.join("Contents/Info.plist")).unwrap();
        make(ours, 2);
        assert_eq!((install(), driver_version(&target), new.exists()), (Ok(()), Some(2), false));
        // A damaged copy is refused and the old one stays.
        fs::write(src.join("Contents/MacOS/VoiceChangerMic"), "changed").unwrap();
        assert_eq!((install(), driver_version(&target), new.exists()), (Err(66), Some(2), false));
        make("com.example.other", 3);
        assert_eq!((install(), driver_version(&target)), (Err(66), Some(2)));
        assert_eq!((remove(), target.exists()), (Ok(()), false));
        // Other people's things are left alone, links too.
        fs::create_dir_all(target.join("Contents")).unwrap();
        make(ours, 4);
        assert_eq!((install(), remove(), target.join("Contents").exists()), (Err(65), Err(65), true));
        fs::remove_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&src, &target).unwrap();
        assert_eq!((install(), remove(), src.exists()), (Err(65), Err(65), true));
    }

    #[test]
    fn helpers_have_the_name_of_their_app() {
        let name = |p: &str| app_of(Path::new(p));
        assert_eq!(name("/Applications/Discord.app/Contents/Frameworks/Discord Helper (Renderer).app/Contents/MacOS/Discord Helper (Renderer)"), Some("Discord".into()));
        assert_eq!(name("/Applications/zoom.us.app/Contents/MacOS/zoom.us"), Some("zoom.us".into()));
        assert_eq!(name("/usr/local/bin/sox"), Some("sox".into()));
        assert_eq!(name(""), None);
        assert!(app_of(&program_of(std::process::id())).is_some());
    }

    #[test]
    fn the_system_answers() {
        assert!(version().starts_with("macOS "), "{}", version());
        assert!(look().accent.is_some());
        assert_eq!(microphone(), Permission::Unknown, "a test program has no Info.plist");
        assert_eq!(listeners("dev.voicechanger.no-such-device"), None);
        // Every microphone of this Mac can be asked, whether somebody listens or not.
        let devices = vc_audio::NativeBackend::new().devices().unwrap();
        assert!(devices.iter().filter(|d| d.input.is_some()).all(|d| listeners(&d.uid).is_some()));
        assert!(open_at_login(true, Path::new("/target/debug/voice-changer")).is_err());
        drop(FullSpeed::begin());
        assert_eq!(numbers(kAudioObjectSystemObject as AudioObjectID, kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal).len(), 1);
    }
}
