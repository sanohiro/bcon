//! One-shot worker results that can wake the main poll loop.
use std::os::{fd::AsRawFd, unix::net::UnixStream};
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(crate) struct Background<T> {
    pub result: Receiver<T>,
    wake: Option<UnixStream>,
}

impl<T: Send + 'static> Background<T> {
    pub fn spawn(name: &str, work: impl FnOnce() -> T + Send + 'static) -> std::io::Result<Self> {
        let (wake, signal) = UnixStream::pair().ok().unzip();
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new().name(name.into()).spawn(move || {
            // Publish the result (or disconnect on unwind) before closing
            // the socket. A completion before poll registration stays ready.
            let _signal = signal;
            let sender = tx;
            let _ = sender.send(work());
        })?;
        Ok(Self { result, wake })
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
    fn descriptor_fallback_still_delivers_results() {
        let mut job = Background::spawn("test-job", || 42).unwrap();
        job.wake = None;
        assert!(!job.register(&mut Vec::new()));
        assert_eq!(job.result.recv().unwrap(), 42);
    }
}
