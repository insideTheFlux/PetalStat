//! One normal window and one overlay per user, the counterpart of `windows/instance.rs`: a locked file says who is
//! first, and a socket beside it lets a later launch ask the first one to show its window. Nothing but that request
//! ever crosses the socket.
//!
//! The lock ends with the process however that ends, so a crash never locks the app out. Only the socket's file can
//! be left over then; the next first instance replaces it.

use crate::error::{Error, Result};
use crate::platform::{Claim, InstanceGuard};
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// File names of the normal window's role; a request means "show the window".
const WINDOW: &str = "petalstat-window";
/// File names of the overlay's role; a request means "close".
const OVERLAY: &str = "petalstat-overlay";
/// How long a later launch waits for the first one, which already has the lock, to open its socket as well.
const SOCKET_WAIT: Duration = Duration::from_secs(1);

/// The first instance: holds the lock, which keeps later launches out, and the socket they write to.
struct First {
    socket: UnixDatagram,
    socket_path: PathBuf,
    /// Released last: the socket's file is gone before anybody else can be first.
    _lock: File,
}

impl InstanceGuard for First {
    fn wait_for_request(&self, timeout: Duration) -> bool {
        // Zero would mean "wait for ever".
        let timeout = timeout.max(Duration::from_millis(1));
        let start = Instant::now();
        let received = self
            .socket
            .set_read_timeout(Some(timeout))
            .and_then(|()| self.socket.recv(&mut [0u8; 8]));
        match received {
            Ok(_) => true,
            Err(e) => {
                // A timeout has used up the time already. Any other failure returns at once, and the caller, who asks
                // again and again, must not spin.
                if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
                    std::thread::sleep(timeout.saturating_sub(start.elapsed()));
                }
                false
            }
        }
    }
}

impl Drop for First {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

fn failed(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn socket_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.sock"))
}

/// Claims the first-instance role `name` in `dir`. A later launch sends a request unless `silent` and gets
/// [`Claim::Second`].
fn claim_named(dir: &Path, name: &str, silent: bool) -> Result<Claim> {
    std::fs::create_dir_all(dir).map_err(failed(dir))?;
    let lock_path = dir.join(format!("{name}.lock"));
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(failed(&lock_path))?;
    let socket_path = socket_path(dir, name);
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            if !silent {
                request_from_first(&socket_path)?;
            }
            return Ok(Claim::Second);
        }
        Err(TryLockError::Error(e)) => return Err(failed(&lock_path)(e)),
    }
    // We hold the lock, so a socket file that is there belongs to nobody any more.
    super::remove(&socket_path)?;
    let socket = UnixDatagram::bind(&socket_path).map_err(failed(&socket_path))?;
    Ok(Claim::First(Box::new(First {
        socket,
        socket_path,
        _lock: lock,
    })))
}

/// Sends a request to the instance that has the lock, giving it a moment to open its socket.
fn request_from_first(socket: &Path) -> Result<()> {
    let start = Instant::now();
    while !request(socket)? {
        if start.elapsed() >= SOCKET_WAIT {
            return Err(Error::Sensor("the running instance does not answer".into()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Sends a request to whoever listens on `socket`; never creates it. `Ok(false)` when nobody does.
fn request(socket: &Path) -> Result<bool> {
    let sender = UnixDatagram::unbound().map_err(failed(socket))?;
    sender.set_nonblocking(true).map_err(failed(socket))?;
    match sender.send_to(b"!", socket) {
        Ok(_) => Ok(true),
        // No such file, or one left over from an instance that was killed.
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => Ok(false),
        // Its queue is full (`ENOBUFS` on macOS): it has requests enough.
        Err(e) if e.kind() == ErrorKind::WouldBlock || e.raw_os_error() == Some(libc::ENOBUFS) => Ok(true),
        Err(e) => Err(failed(socket)(e)),
    }
}

/// Claims the role of the one normal-window instance. `dir` is a folder of this user's alone.
pub(in crate::platform) fn claim(dir: &Path, silent: bool) -> Result<Claim> {
    claim_named(dir, WINDOW, silent)
}

/// Claims the role of the one overlay. A later overlay launch leaves quietly (it sends no request: to the overlay
/// that means "close").
pub(in crate::platform) fn claim_overlay(dir: &Path) -> Result<Claim> {
    claim_named(dir, OVERLAY, true)
}

/// Asks the running overlay to close. `Ok(false)` when there is none.
pub(in crate::platform) fn close_overlay(dir: &Path) -> Result<bool> {
    request(&socket_path(dir, OVERLAY))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway folder, removed when the test ends. Its path is short: a socket's path has room for about 100 bytes.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("petal-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn first(claim: Result<Claim>) -> Box<dyn InstanceGuard> {
        match claim.unwrap() {
            Claim::First(guard) => guard,
            Claim::Second => panic!("expected to be first"),
        }
    }

    #[test]
    fn the_second_claim_loses_and_asks_the_first_to_show() {
        let dir = Scratch::new("show");
        let guard = first(claim(&dir.0, false));
        // Nothing has asked yet.
        assert!(!guard.wait_for_request(Duration::from_millis(20)));
        assert!(matches!(claim(&dir.0, false).unwrap(), Claim::Second));
        assert!(
            guard.wait_for_request(Duration::from_millis(500)),
            "the request was not delivered"
        );
        // One request is one wake-up.
        assert!(!guard.wait_for_request(Duration::from_millis(20)));
    }

    #[test]
    fn a_silent_second_launch_exits_without_asking() {
        let dir = Scratch::new("silent");
        let guard = first(claim(&dir.0, true));
        assert!(matches!(claim(&dir.0, true).unwrap(), Claim::Second));
        assert!(!guard.wait_for_request(Duration::from_millis(50)));
    }

    #[test]
    fn the_role_is_free_again_once_the_first_instance_is_gone() {
        let dir = Scratch::new("release");
        drop(first(claim(&dir.0, false)));
        assert!(!socket_path(&dir.0, WINDOW).exists());
        drop(first(claim(&dir.0, false)));
    }

    #[test]
    fn a_socket_left_by_a_killed_instance_is_replaced() {
        let dir = Scratch::new("stale");
        std::fs::create_dir_all(&dir.0).unwrap();
        // Dropping the socket leaves its file, as a killed process does.
        drop(UnixDatagram::bind(socket_path(&dir.0, WINDOW)).unwrap());
        assert!(!request(&socket_path(&dir.0, WINDOW)).unwrap(), "nobody listens");
        let guard = first(claim(&dir.0, false));
        assert!(matches!(claim(&dir.0, false).unwrap(), Claim::Second));
        assert!(guard.wait_for_request(Duration::from_millis(500)));
    }

    #[test]
    fn a_launch_during_the_first_ones_start_waits_for_its_socket() {
        let dir = Scratch::new("early");
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = socket_path(&dir.0, WINDOW);
        let later = {
            let path = path.clone();
            std::thread::spawn(move || request_from_first(&path))
        };
        std::thread::sleep(Duration::from_millis(100));
        let socket = UnixDatagram::bind(&path).unwrap();
        later.join().unwrap().unwrap();
        assert_eq!(socket.recv(&mut [0u8; 8]).unwrap(), 1);
    }

    #[test]
    fn a_close_request_reaches_the_overlay_and_nothing_is_created_without_one() {
        let dir = Scratch::new("close");
        assert!(!close_overlay(&dir.0).unwrap());
        assert!(!dir.0.exists(), "asking must not create anything");
        let guard = first(claim_overlay(&dir.0));
        assert!(matches!(claim_overlay(&dir.0).unwrap(), Claim::Second));
        assert!(
            !guard.wait_for_request(Duration::from_millis(20)),
            "a second overlay leaves the first alone"
        );
        assert!(close_overlay(&dir.0).unwrap());
        assert!(guard.wait_for_request(Duration::from_millis(500)));
        drop(guard);
        assert!(!close_overlay(&dir.0).unwrap(), "the socket goes with its holder");
    }

    #[test]
    fn the_window_and_the_overlay_do_not_get_in_each_others_way() {
        let dir = Scratch::new("both");
        let window = first(claim(&dir.0, false));
        let overlay = first(claim_overlay(&dir.0));
        assert!(close_overlay(&dir.0).unwrap());
        assert!(overlay.wait_for_request(Duration::from_millis(500)));
        assert!(!window.wait_for_request(Duration::from_millis(20)));
    }

    #[test]
    fn many_requests_never_block_the_sender() {
        let dir = Scratch::new("flood");
        let guard = first(claim(&dir.0, false));
        let start = Instant::now();
        for _ in 0..2000 {
            assert!(request(&socket_path(&dir.0, WINDOW)).unwrap());
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(guard.wait_for_request(Duration::from_millis(500)));
    }
}
