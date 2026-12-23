//! How the program ends: at once. The library that runs the voices cleans up when a program exits, and if a thread
//! still loads a network then, for example because the user quits in the first minute, the program crashes at its very end.
//! The next start would tell the user about it.

use std::process::{Command, ExitCode};

const CHILD: &str = "VC_TEST_LEAVES";

unsafe extern "C" {
    fn atexit(f: extern "C" fn()) -> i32;
}

/// Stands in for the cleaning up of that library.
extern "C" fn crash() {
    std::process::abort();
}

fn main() -> ExitCode {
    if std::env::var_os(CHILD).is_some() {
        println!("saved");
        // SAFETY: the function may run at any time.
        unsafe { atexit(crash) };
        voice_changer::platform::leave(7);
    }
    let me = std::env::current_exe().expect("this program has a file");
    let child = Command::new(me).env(CHILD, "1").output().expect("it starts again");
    assert_eq!((child.status.code(), String::from_utf8_lossy(&child.stdout).trim()), (Some(7), "saved"), "{child:?}");
    println!("test the_program_ends_at_once ... ok");
    ExitCode::SUCCESS
}
