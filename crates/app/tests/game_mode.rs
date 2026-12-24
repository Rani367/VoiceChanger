//! What Game Mode Test (`examples/game_mode`) says at the end, and what Game Mode does to a program. `packaging/macos/game-test/check.sh`
//! tries the finished app.
#![cfg(target_os = "macos")]

#[path = "../examples/game_mode/mac.rs"]
#[allow(dead_code)]
mod mac;
#[path = "../examples/game_mode/plan.rs"]
#[allow(dead_code)]
mod plan;

/// The role decides, not the thread: a high priority does not survive in the background, and the role can be had back.
#[test]
fn the_role_of_a_program_outranks_the_priority_of_its_threads() {
    if mac::game_mode() == Some(true) {
        // Then macOS holds down the app that this program belongs to, and with it everything that it started.
        return println!("SKIPPED: a game fills the screen");
    }
    let inside = std::process::Command::new("sysctl").args(["-n", "kern.hv_vmm_present"]).output().unwrap().stdout;
    if inside.starts_with(b"1") {
        return println!("SKIPPED: a virtual Mac gives its programs other roles");
    }
    let started = std::sync::Barrier::new(2);
    let seen = std::sync::Barrier::new(2);
    // Nothing may panic before the thread is let go: the scope would wait for it for ever.
    let priority = |role: fn() -> bool| role().then(mac::voice_priority).flatten();
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("voice-test".into())
            .spawn_scoped(s, || {
                voice_changer::platform::compute_thread();
                started.wait();
                seen.wait();
            })
            .unwrap();
        started.wait();
        let high = priority(|| mac::take_role(mac::BEHIND));
        let low = priority(mac::go_to_background);
        let role = mac::role();
        let again = priority(|| mac::take_role(mac::BEHIND));
        seen.wait();
        assert_eq!(role, mac::BACKGROUND);
        // Whoever starts the tests with `nice` takes as much away.
        // SAFETY: only reads a number.
        let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        assert!(high > Some(50 - nice) && low.is_some_and(|p| p <= 4) && again == high, "{high:?}, {low:?}, {again:?}, nice {nice}");
    });
}

/// A thread that ends while it is a member of a work group would take the whole program with it.
#[test]
fn threads_with_a_deadline_come_and_go() {
    for band in [mac::Band::RealTime, mac::Band::WithDevice, mac::Band::WithEachOther] {
        mac::next_threads(band, 8);
        std::thread::spawn(mac::voice_thread).join().unwrap();
        // A computer without a sound device has no group for the second one.
        assert!(mac::REFUSED.get().is_none() || band == mac::Band::WithDevice, "{band:?}: {:?}", mac::REFUSED.get());
    }
    std::thread::spawn(|| {
        let mut pace = mac::Pace::join().unwrap();
        (0..3).for_each(|_| pace.begin(0.05));
    })
    .join()
    .unwrap();
}
