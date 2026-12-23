//! What only macOS can say or do: whether Game Mode is on, what the system took from a program, and threads with a deadline.

use objc2_core_audio::*;
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr::{NonNull, null, null_mut},
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
};

// ---- Game Mode -----------------------------------------------------------------------------------

unsafe extern "C" {
    fn notify_register_check(name: *const c_char, token: *mut c_int) -> u32;
    fn notify_get_state(token: c_int, state: *mut u64) -> u32;
}

/// The last number that the system told everybody under this name. The names are not documented by Apple; they are what
/// macOS 27 sends out when Game Mode changes.
fn told(name: &'static CStr, token: &OnceLock<Option<c_int>>) -> Option<u64> {
    let token = token.get_or_init(|| {
        let mut token = 0;
        // SAFETY: a name and a place for one number.
        (unsafe { notify_register_check(name.as_ptr(), &mut token) } == 0).then_some(token)
    });
    let mut state = 0;
    // SAFETY: the token is registered, and the place holds one number.
    (unsafe { notify_get_state((*token)?, &mut state) } == 0).then_some(state)
}

/// `None` if this system does not say.
pub fn game_mode() -> Option<bool> {
    static TOKEN: OnceLock<Option<c_int>> = OnceLock::new();
    told(c"com.apple.system.console_mode_changed", &TOKEN).map(|n| n != 0)
}

// ---- what the system thinks of this program ------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
struct Usage {
    id: [u8; 16],
    /// `struct rusage_info_v6` after its first field, with room to spare.
    n: [u64; 64],
}

unsafe extern "C" {
    fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    static mach_task_self_: u32;
    fn task_policy_get(task: u32, flavor: u32, info: *mut c_int, count: *mut u32, default: *mut c_int) -> c_int;
    fn task_policy_set(task: u32, flavor: u32, info: *mut c_int, count: u32) -> c_int;
    fn task_threads(task: u32, list: *mut *mut u32, count: *mut u32) -> c_int;
    fn thread_info(thread: u32, flavor: u32, info: *mut c_int, count: *mut u32) -> c_int;
    fn mach_port_deallocate(task: u32, name: u32) -> c_int;
    fn mach_vm_deallocate(task: u32, address: u64, size: u64) -> c_int;
}

/// Clock cycles that this program has used so far, on all cores and on the fast ones.
pub fn cycles() -> (u64, u64) {
    let mut u = Usage { id: [0; 16], n: [0; 64] };
    // SAFETY: version 6 is shorter than the buffer.
    let failed = unsafe { proc_pid_rusage(libc::getpid(), 6, (&raw mut u).cast()) };
    if failed == 0 { (u.n[30], u.n[39]) } else { (0, 0) }
}

const CATEGORY: u32 = 1;

/// The role that the system gave this program, as `task_role_t` counts them.
pub fn role() -> c_int {
    let (mut role, mut count, mut default) = (0, 1, 0);
    // SAFETY: the policy is one number.
    unsafe { task_policy_get(mach_task_self_, CATEGORY, &mut role, &mut count, &mut default) };
    role
}

/// An app with windows that is not in front: `TASK_BACKGROUND_APPLICATION`, which has nothing to do with the next one.
pub const BEHIND: c_int = 2;
/// Slow cores only, lowest priority: what Game Mode gives to other apps.
pub const BACKGROUND: c_int = 8;

/// Asks for a role. macOS lets every program do that for itself.
pub fn take_role(mut role: c_int) -> bool {
    // SAFETY: the policy is one number.
    unsafe { task_policy_set(mach_task_self_, CATEGORY, &mut role, 1) == 0 }
}

/// Gives this program the role that Game Mode gives to other apps, for trying things without a game. The system does it
/// with the same call; its two numbers (role, background) are in no public header.
pub fn go_to_background() -> bool {
    // SAFETY: affects only this program.
    unsafe { libc::setpriority(6, 0, 6) == 0 }
}

pub fn role_name(role: c_int) -> &'static str {
    match role {
        0 => "none",
        1 => "in front",
        2 => "behind",
        6 => "no window",
        7 => "usual",
        8 => "background",
        9 => "wanted",
        _ => "other",
    }
}

/// Priority, right now, of the threads that compute the voice. Those of engines that wait for their turn have a lower one.
pub fn voice_priority() -> Option<i32> {
    let (mut list, mut n) = (null_mut(), 0);
    let mut highest = None;
    // SAFETY: the list and every right in it belong to us and are given back; `info` holds what the kernel writes,
    // whose name is at most 64 bytes and ends with a zero.
    unsafe {
        if task_threads(mach_task_self_, &mut list, &mut n) != 0 {
            return None;
        }
        for i in 0..n as usize {
            let (thread, mut info, mut count) = (*list.add(i), [0 as c_int; 28], 28);
            if thread_info(thread, 5, info.as_mut_ptr(), &mut count) == 0 && CStr::from_ptr(info[12..].as_ptr().cast()).to_bytes().starts_with(b"voice-") {
                let now = info[9];
                highest = highest.max(Some(now));
            }
            mach_port_deallocate(mach_task_self_, thread);
        }
        mach_vm_deallocate(mach_task_self_, list as u64, 4 * u64::from(n));
    }
    highest
}

// ---- threads with a deadline ---------------------------------------------------------------------

/// How a thread asks macOS for time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Band {
    /// As the app does it today: a fixed high priority.
    #[default]
    Steady,
    /// A promise: so much computing in every period, done before a deadline.
    RealTime,
    /// The same, and in the work group of the usual output device.
    WithDevice,
    /// The same in a work group of our own, as Apple asks of threads whose rhythm is not the device's.
    WithEachOther,
}

#[repr(C)]
struct Token([u32; 10]);
type Group = *mut c_void;

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioWorkIntervalCreate(name: *const c_char, clock: u32, attributes: *const c_void) -> Group;
}
unsafe extern "C" {
    fn os_workgroup_join(group: Group, token: *mut Token) -> c_int;
    fn os_workgroup_leave(group: Group, token: *mut Token);
    fn os_workgroup_interval_start(group: Group, start: u64, deadline: u64, data: *mut c_void) -> c_int;
    fn os_workgroup_interval_finish(group: Group, data: *mut c_void) -> c_int;
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut [u32; 2]) -> c_int;
}

/// The work group of the usual output device. Asking for it starts nothing.
fn group_of_device() -> Group {
    let address = |selector| AudioObjectPropertyAddress { mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain };
    let (mut device, mut size, mut group): (u32, u32, Group) = (0, 4, null_mut());
    // SAFETY: sizes and places match what the two properties hold.
    unsafe {
        AudioObjectGetPropertyData(kAudioObjectSystemObject as _, NonNull::from(&mut address(kAudioHardwarePropertyDefaultOutputDevice)), 0, null(), NonNull::from(&mut size), NonNull::from(&mut device).cast());
        size = 8;
        let failed = AudioObjectGetPropertyData(device, NonNull::from(&mut address(kAudioDevicePropertyIOThreadOSWorkgroup)), 0, null(), NonNull::from(&mut size), NonNull::from(&mut group).cast());
        if failed == 0 { group } else { null_mut() }
    }
}

/// One of our own, for as long as the program runs.
fn own_group() -> Group {
    static OWN: OnceLock<usize> = OnceLock::new();
    // SAFETY: a name that lives for ever; 32 is the clock of `mach_absolute_time`.
    *OWN.get_or_init(|| unsafe { AudioWorkIntervalCreate(c"voice".as_ptr(), 32, null()) } as usize) as Group
}

/// A thread must leave its group before it ends, or the system ends the program.
struct Member(Group, Token);
impl Drop for Member {
    fn drop(&mut self) {
        // SAFETY: this thread joined with this token and has not left.
        unsafe { os_workgroup_leave(self.0, &mut self.1) }
    }
}

thread_local! {
    static MEMBER: std::cell::RefCell<Option<Member>> = const { std::cell::RefCell::new(None) };
}

fn join(group: Group) -> Result<(), String> {
    if group.is_null() {
        return Err("there is no work group".into());
    }
    let mut token = Token([0; 10]);
    // SAFETY: a living group and a place for its token.
    match unsafe { os_workgroup_join(group, &mut token) } {
        0 => {
            MEMBER.set(Some(Member(group, token)));
            Ok(())
        }
        e => Err(format!("joining the work group failed: {}", std::io::Error::from_raw_os_error(e))),
    }
}

/// Ticks of `mach_absolute_time` in so many seconds.
fn ticks(seconds: f64) -> u64 {
    static PER_SECOND: OnceLock<f64> = OnceLock::new();
    let per_second = PER_SECOND.get_or_init(|| {
        let mut nanoseconds = [1u32; 2];
        // SAFETY: writes numerator and denominator.
        unsafe { mach_timebase_info(&mut nanoseconds) };
        1e9 * f64::from(nanoseconds[1]) / f64::from(nanoseconds[0])
    });
    (seconds * per_second) as u64
}

/// `computing` seconds in every `period`, done `within` seconds. The kernel takes at most 50 ms of computing.
pub fn real_time(period: f64, computing: f64, within: f64) -> Result<(), String> {
    let t = |s| ticks(s) as u32;
    let mut p = libc::thread_time_constraint_policy_data_t { period: t(period), computation: t(computing), constraint: t(within), preemptible: 1 };
    // SAFETY: affects only this thread; the structure matches its flavour and count.
    let e = unsafe {
        libc::thread_policy_set(libc::pthread_mach_thread_np(libc::pthread_self()), libc::THREAD_TIME_CONSTRAINT_POLICY as _, (&raw mut p).cast(), libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT)
    };
    if e == 0 { Ok(()) } else { Err(format!("the system refused real time: {e}")) }
}

/// What the next threads of an engine do before they compute: the band, and the length of a block in frames of 10 ms.
static BAND: AtomicU8 = AtomicU8::new(0);
static BLOCK: AtomicU8 = AtomicU8::new(8);
/// What went wrong with one of them.
pub static REFUSED: OnceLock<String> = OnceLock::new();

pub fn next_threads(band: Band, block: usize) {
    BAND.store(band as u8, Relaxed);
    BLOCK.store(block as u8, Relaxed);
}

/// For [`vc_voice::runtime::Runtime::open`].
pub fn voice_thread() {
    voice_changer::platform::compute_thread();
    let band = match BAND.load(Relaxed) {
        0 => return,
        1 => Band::RealTime,
        2 => Band::WithDevice,
        _ => Band::WithEachOther,
    };
    // Below the period, so that a thread that is late never holds a core for a whole one.
    let block = 0.01 * f64::from(BLOCK.load(Relaxed));
    let done = real_time(block, (0.4 * block).min(0.05), 0.85 * block).and_then(|()| match band {
        Band::WithDevice => join(group_of_device()),
        Band::WithEachOther => join(own_group()),
        _ => Ok(()),
    });
    if let Err(e) = done {
        let _ = REFUSED.set(e);
    }
}

/// The thread that sets the pace of our own group.
pub struct Pace(bool);
impl Pace {
    pub fn join() -> Result<Self, String> {
        join(own_group()).map(|()| Self(false))
    }
    /// A block is handed over: its result is due in so many seconds.
    pub fn begin(&mut self, within: f64) {
        // SAFETY: this thread is a member, and an interval that has begun is finished first.
        unsafe {
            if self.0 {
                os_workgroup_interval_finish(own_group(), null_mut());
            }
            let now = mach_absolute_time();
            self.0 = os_workgroup_interval_start(own_group(), now, now + ticks(within), null_mut()) == 0;
        }
    }
}
impl Drop for Pace {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: as above.
            unsafe { os_workgroup_interval_finish(own_group(), null_mut()) };
        }
        MEMBER.take();
    }
}
