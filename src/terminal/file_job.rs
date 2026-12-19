//! Keep filesystem latency off the display thread. Only the submitting pane
//! pauses its parser, preserving the order of placement and cursor commands.
use super::{kitty, session_image::SessionImageOpener, KittyPlacement, Terminal};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

type Decoded = Result<kitty::KittyDecodeResult, String>;
type Output = (Option<SessionImageOpener>, Decoded);

pub(super) struct Command {
    pub action: kitty::KittyAction,
    pub quiet: u8,
    pub client_requested_response: bool,
    pub reply: kitty::ReplyKeys,
    pub number: u32,
    pub recycle: Option<kitty::KittyTransmission>,
    pub spec: KittyPlacement,
}

pub(super) struct Job {
    command: Command,
    worker: std::thread::JoinHandle<Output>,
    deadline: Instant,
}

// A timed-out filesystem syscall may remain in the kernel. Count these
// workers even after a pane has closed, until the syscall actually returns.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Terminal {
    pub fn file_pending(&self) -> bool {
        self.file_job.is_some()
    }

    pub(super) fn start_file(
        &mut self,
        command: Command,
        decode: impl FnOnce() -> Output + Send + 'static,
    ) {
        if ACTIVE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 8).then_some(n + 1)
            })
            .is_ok()
        {
            let permit = Permit;
            let worker = std::thread::Builder::new()
                .name("bcon-image".into())
                .spawn(move || {
                    let _permit = permit;
                    decode()
                });
            if let Ok(worker) = worker {
                self.file_job = Some(Job {
                    command,
                    worker,
                    deadline: Instant::now() + Duration::from_secs(5),
                });
                return;
            }
        }
        self.complete_decode(command, Err(kitty::FILE_READ_ERROR.into()));
    }

    pub(super) fn poll_file(&mut self) {
        let Some(job) = &self.file_job else { return };
        let ready = job.worker.is_finished();
        if !ready && Instant::now() < job.deadline {
            return;
        }
        let job = self.file_job.take().unwrap();
        let result = if ready {
            job.worker.join().ok().map(|(slot, result)| {
                self.image_opener = slot;
                result
            })
        } else {
            log::warn!("Kitty file transfer timed out");
            None
        };
        self.grid.output_changed |= !matches!(job.command.action,
            kitty::KittyAction::Query | kitty::KittyAction::Transmit);
        self.complete_decode(
            job.command,
            result.unwrap_or_else(|| Err(kitty::FILE_READ_ERROR.into())),
        );
        self.images.prune_evicted(&mut self.grid);
        self.images.sync_placements(self.grid.placed_image_ids());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_read_holds_only_its_pane_and_times_out() {
        for action in [kitty::KittyAction::Query, kitty::KittyAction::Transmit] {
            check_stalled_read(action);
        }
    }

    fn check_stalled_read(action: kitty::KittyAction) {
        let mut pane = Terminal::new(10, 3).unwrap();
        let (release, blocked) = std::sync::mpsc::channel();
        let command = Command {
            action,
            quiet: 0,
            client_requested_response: true,
            reply: kitty::ReplyKeys {
                id: 7,
                ..Default::default()
            },
            number: 0,
            recycle: None,
            spec: KittyPlacement::from_params(&Default::default()),
        };
        pane.start_file(command, move || {
            let _ = blocked.recv_timeout(Duration::from_secs(10));
            (None, Err(kitty::FILE_READ_ERROR.into()))
        });
        pane.grid.output_changed = false;
        pane.read_buf[0] = b'x';
        pane.pending_output = 0..1;
        assert_eq!(pane.process_pty_output(1).unwrap(), 0);
        assert!(pane.kitty_replies.borrow().is_empty());
        pane.file_job.as_mut().unwrap().deadline = Instant::now();
        pane.process_pty_output(1).unwrap();
        assert!(!pane.file_pending());
        assert_eq!(pane.kitty_replies.borrow().len(), 1);
        assert!(!pane.grid.output_changed);
        assert_eq!(pane.process_pty_output(1).unwrap(), 1);
        assert_eq!(pane.grid.cell(0, 0).ch(), 'x');
        assert!(pane.grid.output_changed);
        release.send(()).unwrap();
    }
}
