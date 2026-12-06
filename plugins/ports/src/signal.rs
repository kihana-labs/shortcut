//! Minimal POSIX signal helpers for stopping the process behind a port.

use std::io;
use std::time::{Duration, Instant};

pub const SIGTERM: i32 = 15;
pub const SIGKILL: i32 = 9;

const ESRCH: i32 = 3;
const POLL: Duration = Duration::from_millis(25);

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Sends `sig` to `pid`. Refuses to target PID 0/1 (process groups and launchd).
#[cfg(unix)]
pub fn send(pid: u32, sig: i32) -> io::Result<()> {
    let pid = i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 1)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: kill(2) takes plain integers and has no memory-safety preconditions.
    if unsafe { kill(pid, sig) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
pub fn send(_pid: u32, _sig: i32) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Whether `pid` still exists (a permission error still means it is alive).
pub fn is_alive(pid: u32) -> bool {
    match send(pid, 0) {
        Ok(()) => true,
        Err(err) => err.raw_os_error() != Some(ESRCH),
    }
}

/// Polls until `pid` exits or `timeout` elapses; returns `true` once it is gone.
pub fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !is_alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn terminates_a_child_process_and_refuses_launchd() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        assert!(is_alive(pid));
        send(pid, SIGTERM).unwrap();
        let _ = child.wait();
        assert!(wait_for_exit(pid, Duration::from_secs(2)));
        assert!(send(1, SIGTERM).is_err());
        assert!(send(0, SIGTERM).is_err());
    }
}
