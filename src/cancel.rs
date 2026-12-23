//! Let a stopped batch unwind its owned CLI process group before launchd's exit deadline.
use anyhow::{Result, ensure};
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, Ordering};
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: c_int) {
    STOP.store(true, Ordering::Relaxed);
}
pub fn install() -> Result<()> {
    unsafe extern "C" {
        fn signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
    }
    for sig in [2, 15] {
        // SAFETY: POSIX SIGINT/SIGTERM, static handler, lock-free atomic operation only.
        ensure!(
            unsafe { signal(sig, stop) } != usize::MAX,
            "cannot initialize batch interruption"
        );
    }
    Ok(())
}
pub fn check() -> Result<()> {
    ensure!(!STOP.load(Ordering::Relaxed), "collection stopped");
    Ok(())
}
