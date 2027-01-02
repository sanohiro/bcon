//! One-shot worker results that can wake the main poll loop.
use std::os::{fd::AsRawFd, unix::net::UnixStream};
use std::sync::mpsc::{self, Receiver, TryRecvError};
#[cfg(any(test, all(target_os = "linux", feature = "seatd")))]
use std::sync::{Arc, Mutex};
use std::thread::Builder;

pub(crate) struct Background<T> {
    pub result: Receiver<T>,
    wake: Option<UnixStream>,
}

impl<T: Send + 'static> Background<T> {
    pub fn spawn(name: &str, work: impl FnOnce() -> T + Send + 'static) -> std::io::Result<Self> {
        Self::start(Builder::new().name(name.into()), work)
    }

    /// Work that owns something the caller must get back. Without a thread it
    /// runs here instead.
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    pub fn spawn_or_run(name: &str, work: impl FnOnce() -> T + Send + 'static) -> Self {
        Self::start_or_run(Builder::new().name(name.into()), work)
    }

    fn start(builder: Builder, work: impl FnOnce() -> T + Send + 'static) -> std::io::Result<Self> {
        let (wake, signal) = UnixStream::pair().ok().unzip();
        let (tx, result) = mpsc::channel();
        builder.spawn(move || {
            // Publish the result (or disconnect on unwind) before closing
            // the socket. A completion before poll registration stays ready.
            let _signal = signal;
            let sender = tx;
            let _ = sender.send(work());
        })?;
        Ok(Self { result, wake })
    }

    #[cfg(any(test, all(target_os = "linux", feature = "seatd")))]
    fn start_or_run<F: FnOnce() -> T + Send + 'static>(builder: Builder, work: F) -> Self {
        let slot = Arc::new(Mutex::new(Some(work)));
        let taken = slot.clone();
        let run = |slot: &Mutex<Option<F>>| {
            let work = slot.lock().unwrap().take().expect("run once");
            work()
        };
        Self::start(builder, move || run(&taken)).unwrap_or_else(|e| {
            log::warn!("Cannot start a thread: {e}");
            let (tx, result) = mpsc::channel();
            let _ = tx.send(run(&slot));
            Self { result, wake: None }
        })
    }

    /// Fall back to the caller's timer if descriptors were exhausted.
    pub fn register(&self, fds: &mut Vec<libc::pollfd>) -> bool {
        let Some(wake) = &self.wake else { return false };
        fds.push(libc::pollfd { fd: wake.as_raw_fd(), events: libc::POLLRDHUP, revents: 0 });
        true
    }

    pub fn completion(&self) -> Option<Result<T, TryRecvError>> {
        match self.result.try_recv() {
            Err(TryRecvError::Empty) => None,
            done => Some(done),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn completion_and_failure_wake_the_waiter_without_a_timer() {
        for fail in [false, true] {
            let (release, wait) = mpsc::channel();
            let job = Background::spawn("test-job", move || {
                wait.recv().unwrap();
                assert!(!fail, "simulated worker failure");
                42
            }).unwrap();
            let mut fds = Vec::new();
            assert!(job.register(&mut fds));
            assert_eq!(job.completion(), None);
            release.send(()).unwrap();
            crate::wait_for_activity(&mut fds, Instant::now() + Duration::from_secs(2));
            assert_ne!(fds[0].revents & libc::POLLRDHUP, 0);
            assert_eq!(job.completion(), Some(if fail { Err(TryRecvError::Disconnected) } else { Ok(42) }));
        }
    }

    #[test]
    fn work_runs_here_when_no_thread_can_start() {
        let here = std::thread::current().id();
        for (stack, same) in [(1 << 20, false), (1 << 60, true)] {
            let job = Background::start_or_run(Builder::new().stack_size(stack),
                move || std::thread::current().id() == here);
            assert_eq!(job.result.recv().unwrap(), same);
        }
    }

    #[test]
    fn descriptor_fallback_still_delivers_results() {
        let mut job = Background::spawn("test-job", || 42).unwrap();
        job.wake = None;
        assert!(!job.register(&mut Vec::new()));
        assert_eq!(job.result.recv().unwrap(), 42);
    }
}
