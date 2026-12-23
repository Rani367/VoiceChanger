//! Keeps the rings in physical memory.
//!
//! A ring touches each page only once per turn, so under memory pressure the system compresses or
//! pages it out, and an IO thread would then wait milliseconds for the page. Best effort: without
//! the lock the ring still works.

/// Locks a live allocation. Returns whether the system agreed. Pair with [`unlock`] before freeing.
pub fn lock<T>(x: &[T]) -> bool {
    imp::set(x.as_ptr().cast(), size_of_val(x), true)
}

pub fn unlock<T>(x: &[T]) {
    imp::set(x.as_ptr().cast(), size_of_val(x), false);
}

/// Gives back to the system what the allocator keeps of memory that was freed. Takes a moment: not while sound flows.
pub fn trim() {
    imp::trim()
}

/// Working set limits that leave room for `locked` bytes. Windows locks at most the minimum working
/// set "minus a small overhead", and that minimum is only about 200 KB by default.
#[cfg_attr(not(windows), allow(dead_code))]
fn working_set(base: (usize, usize), locked: usize, page: usize) -> (usize, usize) {
    if locked == 0 {
        return base;
    }
    // A range that is not page aligned touches one page more; the rest is for the "overhead".
    let extra = locked.next_multiple_of(page) + 32 * page;
    (base.0 + extra, base.1 + extra)
}

#[cfg(unix)]
mod imp {
    pub fn set(p: *const libc::c_void, n: usize, on: bool) -> bool {
        // SAFETY: the range is exactly a live allocation; locking does not change its contents.
        unsafe { if on { libc::mlock(p, n) == 0 } else { libc::munlock(p, n) == 0 } }
    }
    /// Large pieces go back at once, see `MallocLargeCache` in `packaging/macos/Info.plist`. The system's call for the
    /// others does nothing on macOS 27.
    pub fn trim() {}
}

#[cfg(windows)]
mod imp {
    use std::{ffi::c_void, sync::Mutex};
    use windows::{
        Win32::{
            Foundation::{CloseHandle, HANDLE},
            Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_INC_WORKING_SET_NAME, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES},
            System::{
                Memory::{
                    GetProcessHeap, GetProcessWorkingSetSizeEx, HEAP_FLAGS, HeapCompact, HeapOptimizeResources, HeapSetInformation, QUOTA_LIMITS_HARDWS_MAX_DISABLE, QUOTA_LIMITS_HARDWS_MIN_DISABLE,
                    SetProcessWorkingSetSizeEx, VirtualLock, VirtualUnlock,
                },
                Threading::{GetCurrentProcess, OpenProcessToken},
            },
        },
        core::PCWSTR,
    };

    const PAGE: usize = 4096;

    /// Rust, the voice engine and the C libraries all use the heap of the process.
    pub fn trim() {
        // HEAP_OPTIMIZE_RESOURCES_INFORMATION: version 1, no flags.
        let all = [1u32, 0];
        // SAFETY: the two numbers are the structure that belongs to this request, and this heap lives as long as the process.
        unsafe {
            let _ = HeapSetInformation(None, HeapOptimizeResources, Some(all.as_ptr().cast()), size_of_val(&all));
            let _ = GetProcessHeap().map(|h| HeapCompact(h, HEAP_FLAGS(0)));
        }
    }

    /// The limits before our first lock, and the bytes locked now.
    static STATE: Mutex<(Option<(usize, usize)>, usize)> = Mutex::new((None, 0));

    /// Every user has the privilege to raise the working set, but it starts switched off. If this
    /// fails, raising the limit may fail too, and `lock` says so.
    unsafe fn enable_privilege() {
        // SAFETY: plain out-parameters; the token is closed on every path.
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token).is_err() {
                return;
            }
            let mut p = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Attributes: SE_PRIVILEGE_ENABLED, ..Default::default() }] };
            if LookupPrivilegeValueW(PCWSTR::null(), SE_INC_WORKING_SET_NAME, &mut p.Privileges[0].Luid).is_ok() {
                let _ = AdjustTokenPrivileges(token, false, Some(&p), 0, None, None);
            }
            let _ = CloseHandle(token);
        }
    }

    pub fn set(p: *const c_void, n: usize, on: bool) -> bool {
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: plain out-parameters and the pseudo handle of this process; the range is exactly a
        // live, committed allocation, and locking does not change its contents.
        unsafe {
            let me = GetCurrentProcess();
            let base = *s.0.get_or_insert_with(|| {
                enable_privilege();
                let (mut min, mut max, mut flags) = (0, 0, 0);
                let _ = GetProcessWorkingSetSizeEx(me, &mut min, &mut max, &mut flags);
                (min, max)
            });
            let resize = |locked: usize| {
                let (min, max) = super::working_set(base, locked, PAGE);
                // Soft limits, as by default: a hint to keep memory, not a guarantee or a ceiling.
                min == 0 || SetProcessWorkingSetSizeEx(me, min, max, QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE).is_ok()
            };
            if on {
                resize(s.1 + n);
                let ok = VirtualLock(p, n).is_ok();
                if ok {
                    s.1 += n;
                } else {
                    resize(s.1);
                }
                ok
            } else {
                // Fails when the range was never locked.
                let ok = VirtualUnlock(p, n).is_ok();
                if ok {
                    s.1 = s.1.saturating_sub(n);
                    resize(s.1);
                }
                ok
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming_harms_nobody() {
        let kept: Vec<Vec<u8>> = (1..200).map(|n| vec![n as u8; 3000 * n]).collect();
        drop((1..200).map(|n| vec![1u8; 5000 * n]).collect::<Vec<_>>());
        trim();
        assert!(kept.iter().enumerate().all(|(i, x)| x.iter().all(|x| *x == i as u8 + 1)));
    }

    #[test]
    fn working_set_makes_room_and_returns_to_normal() {
        let base = (204_800, 1_413_120); // Windows defaults
        let two_rings = 2 * (1 << 17) * 4;
        let (min, max) = working_set(base, two_rings, 4096);
        assert!(min > two_rings + 4096 && max - min == base.1 - base.0);
        assert_eq!(working_set(base, 0, 4096), base);
        assert_eq!(working_set(base, 1, 4096).0, base.0 + 33 * 4096);
    }

    #[test]
    fn a_ring_sized_buffer_can_be_locked() {
        let x = vec![0u32; 1 << 17];
        assert!(lock(&x));
        unlock(&x);
    }
}
