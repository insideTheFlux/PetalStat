//! Waits, on a thread of its own, for later launches to ask the first instance to show its window, and calls a
//! function for each request. Stops (and releases the instance guard) when dropped.

use crate::platform::InstanceGuard;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// How long one wait lasts; also how quickly the thread notices that it should stop.
const WAIT: Duration = Duration::from_millis(250);

pub(super) struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Starts watching `guard`. `on_request` runs on the watcher's thread for every request.
    pub(super) fn start(
        guard: Box<dyn InstanceGuard>,
        on_request: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("instance-watcher".into())
            .spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    if guard.wait_for_request(WAIT) {
                        on_request();
                    }
                }
            })
            .map_err(|e| eprintln!("petalstat: instance watcher thread: {e}"))
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    /// Reports `requests` requests, then waits quietly like a real guard.
    struct Fake {
        requests: AtomicUsize,
        released: Arc<AtomicBool>,
    }

    impl InstanceGuard for Fake {
        fn wait_for_request(&self, timeout: Duration) -> bool {
            if self.requests.load(Ordering::SeqCst) > 0 {
                self.requests.fetch_sub(1, Ordering::SeqCst);
                return true;
            }
            std::thread::sleep(timeout.min(Duration::from_millis(20)));
            false
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.released.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn every_request_calls_back_and_dropping_stops_the_thread_and_frees_the_guard() {
        let seen = Arc::new(AtomicUsize::new(0));
        let released = Arc::new(AtomicBool::new(false));
        let guard = Box::new(Fake {
            requests: AtomicUsize::new(3),
            released: Arc::clone(&released),
        });
        let counter = Arc::clone(&seen);
        let watcher = Watcher::start(guard, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let start = Instant::now();
        while seen.load(Ordering::SeqCst) < 3 && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(seen.load(Ordering::SeqCst), 3);
        assert!(!released.load(Ordering::SeqCst), "the guard lives while watching");
        drop(watcher);
        assert!(
            released.load(Ordering::SeqCst),
            "dropping the watcher releases the guard"
        );
        assert_eq!(seen.load(Ordering::SeqCst), 3);
    }
}
