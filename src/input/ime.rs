//! fcitx5 D-Bus IME integration
//!
//! Implement Japanese input (IME) via fcitx5 D-Bus interface.
//! D-Bus communication runs in a separate thread (tokio runtime),
//! communicating with main thread via mpsc channel.
//! Works normally even if fcitx5 is not running (fallback).

use super::evdev::{KeyAction, RawKeyEvent};
use anyhow::{anyhow, Result};
use log::{debug, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// Discover the desktop session bus without mutating the process environment.
pub fn ensure_ime_environment() -> Option<String> {
    if nix::unistd::Uid::effective().is_root() {
        return None;
    }
    if let Ok(address) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        return Some(address);
    }
    let runtime_bus = format!("/run/user/{}/bus", nix::unistd::Uid::effective());
    if std::os::unix::net::UnixStream::connect(&runtime_bus).is_ok() {
        return Some(format!("unix:path={runtime_bus}"));
    }
    None
}

fn start_fcitx5(address: &str) {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("fcitx5");
    cmd.arg("-d")
        .env("DBUS_SESSION_BUS_ADDRESS", address)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    unsafe { cmd.pre_exec(crate::utils::unblock_vt_signals); }
    match cmd.spawn() {
        Ok(mut child) => {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        Err(e) => warn!("Could not start fcitx5: {e}"),
    }
}

/// Dropping the sender closes the private launcher pipe on the supervisor thread.
pub struct UserBus {
    pub address: String,
    _lifetime: mpsc::Sender<()>,
}

fn wait_for_launcher(
    mut output: impl std::io::Read + std::os::fd::AsRawFd,
    timeout: std::time::Duration,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::time::Instant;
    let deadline = Instant::now() + timeout;
    let mut ready = [0; 6];
    let mut pos = 0;
    while pos < ready.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        let mut fd = libc::pollfd {
            fd: output.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let n = unsafe { libc::poll(&mut fd, 1, left.as_millis().max(1) as i32) };
        if n < 0 {
            let error = Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if n == 0 {
            continue;
        }
        match output.read(&mut ready[pos..]) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => pos += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        if !b"ready\n".starts_with(&ready[..pos]) {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}

/// Start the service-mode bus and IME with the authenticated user's credentials.
/// Only the unprivileged launcher touches the user's files and socket.
pub fn start_user_bus(uid: u32) -> Result<UserBus> {
    use nix::unistd::{getgrouplist, setgid, setgroups, setuid, Uid, User};
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    anyhow::ensure!(uid != 0, "IME requires a non-root login");
    let user = User::from_uid(Uid::from_raw(uid))?.ok_or_else(|| anyhow!("unknown UID {uid}"))?;
    let name = std::ffi::CString::new(user.name.as_str())?;
    let groups = getgrouplist(&name, user.gid)?;
    let runtime = format!("/run/user/{uid}");
    let private = match std::fs::symlink_metadata(&runtime) {
        Ok(m) if m.is_dir() && m.uid() == uid && m.mode() & 0o777 == 0o700 => {
            format!("{runtime}/bcon-ime")
        }
        _ => format!("/tmp/bcon-ime-{uid}"),
    };
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let socket = format!("{private}/bus-{}-{serial}", std::process::id());
    let address = format!("unix:path={socket}");
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", include_str!("start-user-ime.sh"), "bcon-ime"])
        .arg(&private)
        .arg(uid.to_string())
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &user.dir)
        .env("USER", &user.name)
        .env("LANG", "ja_JP.UTF-8")
        .env(
            "XDG_RUNTIME_DIR",
            if private.starts_with("/tmp/") {
                &private
            } else {
                &runtime
            },
        )
        .env("DBUS_SESSION_BUS_ADDRESS", &address)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            nix::unistd::setsid()?;
            crate::utils::unblock_vt_signals()
        });
    }
    // Resolve NSS groups in the parent. Command propagates credential and exec failures.
    if Uid::effective().is_root() {
        crate::utils::isolate_child_fds(&mut cmd)?;
        unsafe {
            cmd.pre_exec(move || {
                setgroups(&groups)?;
                setgid(user.gid)?;
                setuid(user.uid)?;
                Ok(())
            });
        }
    } else {
        anyhow::ensure!(Uid::effective() == user.uid, "wrong IME account");
    }
    let mut child = cmd.spawn()?;
    let lifetime = child.stdin.take().expect("requested piped stdin");
    let stdout = child.stdout.take().expect("requested piped stdout");
    // The child is the session leader and has not been reaped. Keep its process
    // group available for cleanup if the launcher or its startup helpers stall.
    let pid = nix::unistd::Pid::from_raw(child.id() as i32);
    if let Err(e) = wait_for_launcher(stdout, std::time::Duration::from_secs(5)) {
        drop(lifetime);
        let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
        let _ = child.wait();
        return Err(anyhow!("User IME startup: {e}"));
    }
    let (shutdown, stopped) = mpsc::channel();
    if let Err(e) = std::thread::Builder::new()
        .name("bcon-ime-supervisor".into())
        .spawn(move || {
            while matches!(stopped.recv_timeout(std::time::Duration::from_secs(1)),
                Err(mpsc::RecvTimeoutError::Timeout))
            {
                if matches!(child.try_wait(), Ok(Some(_))) { return; }
            }
            drop(lifetime);
            // The launcher owns a private session. Only signal its group
            // while we still own an unreaped child with that PID.
            for _ in 0..20 {
                match child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                    Err(_) => break,
                }
            }
            if matches!(child.try_wait(), Ok(None)) {
                let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
            }
            let _ = child.wait();
        })
    {
        let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
        while nix::sys::wait::waitpid(pid, None) == Err(nix::errno::Errno::EINTR) {}
        return Err(e.into());
    }
    Ok(UserBus {
        address,
        _lifetime: shutdown,
    })
}

// === Type definitions ===

/// Events from IME to main thread
pub enum ImeEvent {
    /// Committed string
    Commit(String),
    /// Preedit update
    Preedit {
        segments: Vec<PreeditSegment>,
        cursor: i32,
    },
    /// Preedit clear
    PreeditClear,
    /// Physical key returned by ProcessKeyEvent, with its original action and XKB text.
    UnhandledKey(RawKeyEvent),
    /// Explicit ForwardKey signal generated by the input method.
    ForwardKey {
        keysym: u32,
        state: u32,
        is_release: bool,
    },
    /// Candidate list update
    UpdateCandidates(CandidateState),
    /// Clear candidates
    ClearCandidates,
}

/// Candidate state
#[derive(PartialEq, Eq)]
pub struct CandidateState {
    /// Candidate list (label, text)
    pub candidates: Vec<(String, String)>,
    /// Selected candidate index
    pub selected_index: i32,
    /// Layout hint: 0=unspecified, 1=vertical, 2=horizontal
    pub layout_hint: i32,
    /// Has previous page
    pub has_prev: bool,
    /// Has next page
    pub has_next: bool,
}

/// Only the visible part of an IME page. Indices stay relative to Fcitx's
/// original page so labels and the selected candidate remain paired.
pub struct CandidateWindow {
    pub rows: std::ops::Range<usize>,
    pub top: f32,
    pub height: f32,
    pub indicator: bool,
}

impl CandidateState {
    pub const PADDING: f32 = 8.0;
    pub const GAP: f32 = 4.0;

    pub fn window(&self, anchor: f32, cell: f32, bottom: f32) -> Option<CandidateWindow> {
        let count = self.candidates.len();
        let step = cell + Self::GAP;
        let base = 2.0 * Self::PADDING - Self::GAP;
        let below = bottom - anchor - cell;
        let above = anchor.min(bottom);
        let paging = self.has_prev || self.has_next;
        let full = base + step * count as f32 + if paging { cell } else { 0.0 };
        let up = below < full && above > below;
        let room = if up { above } else { below };
        // With only one row of space the candidate takes priority over arrows.
        let indicator = paging && room >= base + step + cell;
        let fixed = base + if indicator { cell } else { 0.0 };
        let visible = count.min(((room - fixed) / step) as usize);
        if visible == 0 { return None; }
        let selected = self.selected_index.max(0) as usize;
        let first = selected.min(count - 1).saturating_sub(visible / 2).min(count - visible);
        let height = fixed + step * visible as f32;
        Some(CandidateWindow {
            rows: first..first + visible,
            height,
            top: if up { above - height } else { anchor + cell },
            indicator,
        })
    }
}

/// Preedit segment
#[derive(PartialEq, Eq)]
pub struct PreeditSegment {
    pub text: String,
    /// Fcitx format flags, including 16 for the conversion target
    pub format: i32,
}

/// Preedit state held by main thread
#[derive(Default)]
pub struct PreeditState {
    pub segments: Vec<PreeditSegment>,
    pub cursor: i32,
}

impl PreeditState {
    pub fn update(&mut self, segments: Vec<PreeditSegment>, cursor: i32) -> bool {
        if self.cursor == cursor && self.segments == segments {
            return false;
        }
        self.segments = segments;
        self.cursor = cursor;
        true
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn clear(&mut self) {
        self.segments.clear();
        self.cursor = 0;
    }

    /// Return full preedit text
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        use std::borrow::Cow;
        match self.segments.as_slice() {
            [] => Cow::Borrowed(""),
            [segment] => Cow::Borrowed(&segment.text),
            segments => Cow::Owned(segments.iter().map(|s| s.text.as_str()).collect()),
        }
    }
}

pub struct PreeditGlyph<'a> {
    pub text: &'a str,
    pub highlighted: bool,
    pub width: usize,
}

pub struct PreeditLine<'a> {
    pub start: usize,
    pub width: usize,
    pub caret: usize,
    pub glyphs: Vec<PreeditGlyph<'a>>,
}

impl PreeditState {
    /// Fit complete clusters in the active pane. Fcitx reports a byte offset
    /// into the original concatenated UTF-8 string, before normalization.
    pub fn layout<'a>(&self, text: &'a str, column: usize, columns: usize) -> PreeditLine<'a> {
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthStr;
        let budget = columns.saturating_sub(1);
        let cursor = usize::try_from(self.cursor).unwrap_or(text.len()).min(text.len());
        let mut segments = self.segments.iter();
        let (mut boundary, mut highlighted) = (0, false);
        let mut glyphs = Vec::new();
        let mut caret = 0;
        for (byte, cluster) in text.grapheme_indices(true) {
            while boundary <= byte {
                let Some(segment) = segments.next() else { break };
                boundary += segment.text.len();
                highlighted = segment.format & 16 != 0;
            }
            let width = cluster.width();
            if width == 0 { continue; }
            if byte + cluster.len() <= cursor { caret += 1; }
            glyphs.push(PreeditGlyph { text: cluster, highlighted, width });
        }
        // Keep the cluster under the caret visible, then fill to its left.
        let mut first = caret;
        let mut width = glyphs.get(caret).map_or(0, |g| g.width.min(budget));
        while first > 0 && width + glyphs[first - 1].width <= budget {
            first -= 1;
            width += glyphs[first].width;
        }
        glyphs.drain(..first);
        width = 0;
        let mut offset = 0;
        for (i, glyph) in glyphs.iter().enumerate() {
            if width + glyph.width > budget {
                glyphs.truncate(i);
                break;
            }
            width += glyph.width;
            if i < caret - first { offset = width; }
        }
        let start = column.min(budget - width);
        PreeditLine { start, width, caret: start + offset, glyphs }
    }
}

#[cfg(test)]
mod preedit_tests {
    use super::*;

    #[test]
    fn candidates_follow_the_selection_without_covering_composition() {
        let mut state = CandidateState {
            candidates: vec![Default::default(); 9], selected_index: 8,
            has_prev: false, has_next: true, layout_hint: 0,
        };
        let normal = state.window(728., 20., 768.).unwrap();
        assert_eq!(normal.rows, 0..9);
        assert_eq!((normal.top, normal.height), (480., 248.));
        for selected in 0..9 {
            state.selected_index = selected;
            let win = state.window(676., 88., 768.).unwrap();
            assert!(win.rows.contains(&(selected as usize)));
            assert!(win.indicator && win.top >= 0. && win.top + win.height <= 676.);
        }
        let small = state.window(8., 20., 64.).unwrap();
        assert_eq!(small.rows, 8..9);
        assert!(!small.indicator);
        assert_eq!(small.top, 28.);
        assert!(state.window(8., 20., 40.).is_none());
        state.candidates.clear();
        assert!(state.window(8., 20., 768.).is_none());
    }

    #[test]
    fn repeated_preedit_keeps_the_same_overlay() {
        let mut state = PreeditState::default();
        let text = |format| vec![PreeditSegment { text: "かな".into(), format }];
        assert!(state.update(text(0), 0));
        assert!(!state.update(text(0), 0));
        assert!(state.update(text(0), 3));
        assert!(state.update(text(16), 3));
        state.clear();
        assert!(state.update(text(16), 3));
    }

    #[test]
    fn preedit_keeps_joined_emoji_intact_across_segments() {
        for emoji in ["👩‍💻", "🇯🇵", "👍🏽", "❤️"] {
            let (head, tail) = emoji.split_at(emoji.chars().next().unwrap().len_utf8());
            let mut state = PreeditState {
                segments: vec![
                    PreeditSegment { text: format!("a{head}"), format: 16 },
                    PreeditSegment { text: format!("{tail}b"), format: 0 },
                ],
                cursor: (1 + head.len()) as i32,
            };
            let text = state.text().into_owned();
            let line = state.layout(&text, 8, 3);
            assert_eq!((line.start, line.width, line.caret), (0, 2, 0));
            assert_eq!(line.glyphs.len(), 1);
            assert_eq!(line.glyphs[0].text, emoji);
            assert!(line.glyphs[0].highlighted);
            state.cursor = (1 + emoji.len()) as i32;
            let line = state.layout(&text, 8, 4);
            assert_eq!((line.start, line.width, line.caret), (0, 3, 2));
            assert_eq!(line.glyphs[0].text, emoji);
            assert!(!line.glyphs[1].highlighted);
        }
    }

    #[test]
    fn composition_fits_next_to_caret_and_keeps_clusters_whole() {
        let mut state = PreeditState {
            segments: vec![
                PreeditSegment { text: "にほ".into(), format: 0 },
                PreeditSegment { text: "んご".into(), format: 16 },
            ],
            cursor: 12,
        };
        let text = state.text().into_owned();
        let line = state.layout(&text, 98, 100);
        assert_eq!((line.start, line.width, line.caret), (91, 8, 99));
        assert!(!line.glyphs[1].highlighted && line.glyphs[2].highlighted);
        let line = state.layout(&text, 9, 5);
        assert_eq!(line.glyphs[0].text, "ん");
        assert_eq!(line.caret, 4);
        state.cursor = 3;
        let line = state.layout(&text, 9, 5);
        assert_eq!((line.caret, line.glyphs[1].text), (2, "ほ"));
        state.segments[0].text = "か".into();
        state.segments[1].text = "\u{3099}字".into();
        let text = state.text();
        let line = state.layout(&text, 0, 3);
        assert_eq!((line.caret, line.glyphs[0].text), (0, "か\u{3099}"));
        assert!(state.layout(&text, 1, 1).glyphs.is_empty());
    }
}

// === zbus proxy definitions ===

#[zbus::proxy(
    interface = "org.fcitx.Fcitx.InputMethod1",
    default_service = "org.fcitx.Fcitx5",
    default_path = "/org/freedesktop/portal/inputmethod"
)]
trait FcitxInputMethod {
    fn create_input_context(
        &self,
        args: Vec<(String, String)>,
    ) -> zbus::Result<(zbus::zvariant::OwnedObjectPath, Vec<u8>)>;
}

#[zbus::proxy(
    interface = "org.fcitx.Fcitx.InputContext1",
    default_service = "org.fcitx.Fcitx5"
)]
trait FcitxInputContext {
    fn process_key_event(
        &self,
        keysym: u32,
        keycode: u32,
        state: u32,
        is_release: bool,
        time: u32,
    ) -> zbus::Result<bool>;

    fn focus_in(&self) -> zbus::Result<()>;
    fn focus_out(&self) -> zbus::Result<()>;
    fn reset(&self) -> zbus::Result<()>;
    fn set_capability(&self, cap: u64) -> zbus::Result<()>;
    fn set_cursor_rect(&self, x: i32, y: i32, w: i32, h: i32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn commit_string(&self, text: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn update_formatted_preedit(
        &self,
        preedit: Vec<(String, i32)>,
        cursor_pos: i32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    fn forward_key(&self, keysym: u32, state: u32, is_release: bool) -> zbus::Result<()>;

    #[zbus(signal, name = "UpdateClientSideUI")]
    fn update_client_side_ui(
        &self,
        preedit: Vec<(String, i32)>,
        cursor_pos: i32,
        aux_up: Vec<(String, i32)>,
        aux_down: Vec<(String, i32)>,
        candidates: Vec<(String, String)>,
        candidate_index: i32,
        layout_hint: i32,
        has_prev: bool,
        has_next: bool,
    ) -> zbus::Result<()>;
}

// === ImeClient ===

#[derive(Default)]
pub struct PaneIme {
    pub client: Option<ImeClient>,
    pub uid: Option<u32>,
    pub next_attempt: Option<std::time::Instant>,
    /// Idle overlay maintenance only. Never authorizes a key or an IME reply.
    pub overlay_checked: Option<(i32, std::time::Instant)>,
    pub preedit: PreeditState,
    pub candidates: Option<CandidateState>,
}

struct EventSender {
    events: mpsc::Sender<ImeEvent>,
    wake: std::os::unix::net::UnixStream,
    notified: Arc<AtomicBool>,
}

impl EventSender {
    fn send(&self, event: ImeEvent) -> Result<(), mpsc::SendError<ImeEvent>> {
        self.events.send(event)?;
        self.notify();
        Ok(())
    }

    /// The channel owns every event. One byte wakes the entire batch.
    fn notify(&self) {
        use std::io::Write;
        if !self.notified.swap(true, Ordering::AcqRel) {
            let _ = (&self.wake).write_all(&[1]);
        }
    }

    /// Queue the signals that already arrived and wake the main thread once.
    /// The text being composed and its candidates belong in the same frame.
    fn forward(&self, first: Option<zbus::Message>, signals: &mut (impl futures_util::Stream<Item = zbus::Message> + Unpin)) {
        let mut next = first;
        let mut queued = false;
        while let Some(signal) = next.take().or_else(|| signals.next().now_or_never().flatten()) {
            queued |= self.queue_signal(&signal);
        }
        if queued { self.notify(); }
    }

    fn queue_signal(&self, signal: &zbus::Message) -> bool {
        let event = if let Some(signal) = CommitString::from_message(signal.clone()) {
            signal.args().map(|args| ImeEvent::Commit(args.text().to_string()))
        } else if let Some(signal) = UpdateFormattedPreedit::from_message(signal.clone()) {
            signal.args().map(|args| {
                if args.preedit().is_empty() { return ImeEvent::PreeditClear; }
                let segments = args.preedit().iter()
                    .map(|(text, format)| PreeditSegment { text: text.clone(), format: *format })
                    .collect();
                ImeEvent::Preedit { segments, cursor: *args.cursor_pos() }
            })
        } else if let Some(signal) = ForwardKey::from_message(signal.clone()) {
            signal.args().map(|args| ImeEvent::ForwardKey {
                keysym: *args.keysym(),
                state: *args.state(),
                is_release: *args.is_release(),
            })
        } else if let Some(signal) = UpdateClientSideUI::from_message(signal.clone()) {
            signal.args().map(|args| {
                if args.candidates().is_empty() { return ImeEvent::ClearCandidates; }
                ImeEvent::UpdateCandidates(CandidateState {
                    candidates: args.candidates().clone(),
                    selected_index: *args.candidate_index(),
                    layout_hint: *args.layout_hint(),
                    has_prev: *args.has_prev(),
                    has_next: *args.has_next(),
                })
            })
        } else {
            return false;
        };
        match event {
            Ok(event) => self.events.send(event).is_ok(),
            Err(e) => { warn!("IME signal parse error: {e}"); false }
        }
    }
}

#[test]
fn repeat_after_preedit_is_exhausted_reaches_the_terminal() {
    let mut keys = std::collections::HashSet::new();
    let mut key = RawKeyEvent {
        alternate: None, keypad: None, num_lock: false, mods_super: false,
        repeat_chord_changed: false, keysym: 0xff08, keycode: 14, xkb_state: 0, locks: 0,
        utf8: "".into(), is_press: true, action: KeyAction::Press, time_usec: 0,
        mods_shift: false, mods_ctrl: false, mods_alt: false,
    };
    assert!(!forward_unhandled(&mut keys, &mut key, true));
    key.action = KeyAction::Repeat;
    assert!(!forward_unhandled(&mut keys, &mut key, true));
    // Kitty event reporting needs a press before it can pair the release.
    let mut term = crate::terminal::Terminal::for_test(10, 3);
    term.grid.keyboard.kitty_flags = 10;
    assert!(forward_unhandled(&mut keys, &mut key, false));
    crate::write_raw_key(&mut term, &key);
    assert_eq!(key.action, KeyAction::Press);
    key.action = KeyAction::Repeat;
    assert!(forward_unhandled(&mut keys, &mut key, false));
    assert_eq!(key.action, KeyAction::Repeat);
    key.action = KeyAction::Release;
    key.is_press = false;
    assert!(forward_unhandled(&mut keys, &mut key, false));
    assert!(term.grid.keyboard.take_release(key.keycode));
    assert!(!forward_unhandled(&mut keys, &mut key, false));
}

fn forward_unhandled(
    keys: &mut std::collections::HashSet<u32>,
    key: &mut RawKeyEvent,
    handled: bool,
) -> bool {
    match key.action {
        KeyAction::Press if handled => {
            keys.remove(&key.keycode);
            false
        }
        KeyAction::Press => {
            keys.insert(key.keycode);
            true
        }
        KeyAction::Repeat if handled => false,
        KeyAction::Repeat => {
            // A held key can outlive the composition that consumed its press.
            // The first repeat to reach the application starts its key sequence.
            if keys.insert(key.keycode) {
                key.action = KeyAction::Press;
            }
            true
        }
        KeyAction::Release => keys.remove(&key.keycode) && !handled,
    }
}

/// fcitx5 IME client
///
/// Held by main thread, sends key events and polls IME events.
pub struct ImeClient {
    /// IME event receiver channel
    event_rx: mpsc::Receiver<ImeEvent>,
    wake: std::os::unix::net::UnixStream,
    notified: Arc<AtomicBool>,
    focus: tokio::sync::watch::Sender<bool>,
    // Only the main loop sends focus. Avoid locking the watch channel
    // on every pointer sample, PTY batch and idle wakeup.
    last_focus: std::cell::Cell<bool>,
    /// Key event sender channel
    key_tx: tokio::sync::mpsc::Sender<RawKeyEvent>,
    /// Dropping the sender cancels even a pending D-Bus connection.
    _cancel: tokio::sync::oneshot::Sender<()>,
    /// IME event loop thread
    thread: std::thread::JoinHandle<()>,
}

/// Dropping an unfinished handshake cancels the connection through ImeClient.
pub struct PendingClient {
    client: ImeClient,
    ready: mpsc::Receiver<Result<()>>,
}

impl PendingClient {
    /// Prepare an unfocused context while the GPU starts. The login session
    /// may still be registering fcitx5 on the existing desktop bus.
    pub fn prepare_session(address: String) -> Result<Self> {
        Self::start(Endpoint { address, launching: true })
    }

    pub fn into_ready(self) -> Option<ImeClient> {
        self.ready.try_recv().ok()?.ok()?;
        Some(self.client)
    }

    fn start(endpoint: Endpoint) -> Result<Self> {
        let (event_tx, event_rx) = mpsc::channel::<ImeEvent>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let (key_tx, key_rx) = tokio::sync::mpsc::channel::<RawKeyEvent>(64);

        let (wake, signal) = std::os::unix::net::UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        signal.set_nonblocking(true)?;
        let notified = Arc::new(AtomicBool::new(false));
        let event_tx = EventSender {
            notified: notified.clone(),
            events: event_tx,
            wake: signal,
        };
        let (focus, focused) = tokio::sync::watch::channel(false);
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("bcon-ime".into())
            .spawn(move || {
                ime_thread(event_tx, key_rx, ready_tx, endpoint, cancelled, focused);
            })
            .map_err(|e| anyhow!("Failed to start IME thread: {}", e))?;

        let client = ImeClient {
            event_rx,
            notified,
            key_tx,
            wake,
            focus,
            last_focus: std::cell::Cell::new(false),
            _cancel: cancel,
            thread,
        };
        Ok(Self { client, ready: ready_rx })
    }
}

impl ImeClient {
    /// Wait only on the background connection worker.
    fn try_new(endpoint: Endpoint) -> Result<Self> {
        let pending = PendingClient::start(endpoint)?;
        match pending.ready.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(result) => result.map(|()| pending.client),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(anyhow!("fcitx5 connection timeout")),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(anyhow!("fcitx5 setup ended before connecting")),
        }
    }

    /// Send key event to IME (non-blocking)
    ///
    /// Returns false if send fails (e.g., IME thread has terminated).
    pub fn send_key(&self, event: &RawKeyEvent) -> bool {
        let Ok(slot) = self.key_tx.try_reserve() else { return false };
        slot.send(event.clone());
        true
    }

    pub fn wake_fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(&self.wake)
    }

    pub fn set_focus(&self, active: bool) {
        if self.last_focus.replace(active) != active {
            self.focus.send_replace(active);
        }
    }

    pub fn disconnected(&self) -> bool {
        self.thread.is_finished()
    }

    /// Get all pending IME events
    pub fn poll_events(&self) -> mpsc::TryIter<'_, ImeEvent> {
        use std::io::Read;
        // The sender can be between setting the flag and writing the byte.
        // Rearm only after reading it, before draining the channel. A racing
        // send either belongs to this batch or posts a new wakeup.
        if self.notified.load(Ordering::Acquire) && matches!((&self.wake).read(&mut [0]), Ok(1)) {
            self.notified.swap(false, Ordering::AcqRel);
        }
        self.event_rx.try_iter()
    }
}

/// Run the potentially blocking launcher and connection handshake off the draw thread.
/// Keep a successfully launched bus address across connection retries.
pub struct ImeAttempt {
    pub bus: Option<UserBus>,
    pub client: Result<ImeClient>,
}

struct Endpoint {
    address: String,
    launching: bool,
}

pub fn connect_in_background(
    uid: Option<u32>,
    address: Option<String>,
    restart_user_daemon: bool,
) -> std::io::Result<crate::utils::background::Background<ImeAttempt>> {
    crate::utils::background::Background::spawn("bcon-ime-connect", move || {
        let mut bus = None;
        let client = (|| {
            let launching = address.is_none() || (uid.is_none() && restart_user_daemon);
            let address = match address {
                Some(address) => {
                    if uid.is_none() && restart_user_daemon {
                        start_fcitx5(&address);
                    }
                    address
                }
                None => {
                    let new_bus = start_user_bus(
                        uid.unwrap_or_else(|| nix::unistd::Uid::effective().as_raw()),
                    )?;
                    let address = new_bus.address.clone();
                    bus = Some(new_bus);
                    address
                }
            };
            ImeClient::try_new(Endpoint { address, launching })
        })();
        ImeAttempt { bus, client }
    })
}

async fn preload_group_mozc(connection: &zbus::Connection) -> zbus::Result<()> {
    let proxy = zbus::Proxy::new(
        connection, "org.fcitx.Fcitx5", "/controller", "org.fcitx.Fcitx.Controller1",
    ).await?;
    let group: String = proxy.call("CurrentInputMethodGroup", &()).await?;
    let (_, methods): (String, Vec<(String, String)>) =
        proxy.call("InputMethodGroupInfo", &(group,)).await?;
    if methods.iter().any(|(name, _)| name == "mozc") {
        // Read-only request. No switch, synthetic key, or reply needed.
        proxy.call_noreply("GetConfig", &("fcitx://config/inputmethod/mozc",)).await?;
        info!("IME: requested Mozc preload for active group");
    }
    Ok(())
}

/// IME thread main function
fn ime_thread(
    event_tx: EventSender,
    key_rx: tokio::sync::mpsc::Receiver<RawKeyEvent>,
    ready_tx: mpsc::Sender<Result<()>>,
    endpoint: Endpoint,
    cancelled: tokio::sync::oneshot::Receiver<()>,
    focused: tokio::sync::watch::Receiver<bool>,
) {
    // Every key passes through this thread while the input method is on.
    crate::utils::priority::raise_thread("IME");
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let _ = ready_tx.send(Err(anyhow!("Failed to create tokio runtime: {}", e)));
            return;
        }
    };

    // Keep the wake socket open through runtime teardown, so EOF cannot
    // repeatedly wake the main loop while background tasks are stopping.
    let startup = ready_tx.clone();
    rt.block_on(async {
        tokio::select! {
            _ = cancelled => {}
            result = ime_async_main(&event_tx, key_rx, ready_tx, endpoint, focused) => {
                // The caller reports an error while it still waits for the connection.
                if let Err(mpsc::SendError(Err(e))) = result.map_or_else(|e| startup.send(Err(e)), |()| Ok(())) {
                    warn!("IME thread error: {e}");
                }
            }
        }
    });
}

/// IME thread async main
async fn ime_async_main(
    event_tx: &EventSender,
    mut key_rx: tokio::sync::mpsc::Receiver<RawKeyEvent>,
    ready_tx: mpsc::Sender<Result<()>>,
    endpoint: Endpoint,
    mut focused: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    let connection = zbus::connection::Builder::address(endpoint.address.as_str())?
        .build()
        .await;
    let connection = match connection {
        Ok(c) => {
            info!("IME: D-Bus session connected");
            c
        }
        Err(e) => {
            let _ = ready_tx.send(Err(anyhow!("Failed to connect to the IME bus: {e}")));
            return Ok(());
        }
    };

    if endpoint.launching {
        // The launcher reports a running process before fcitx owns its bus
        // name. Subscribe first so registration cannot race the owner check.
        // The caller drops the cancellation sender if the handshake runs late.
        let dbus = zbus::fdo::DBusProxy::new(&connection).await?;
        let name = "org.fcitx.Fcitx5";
        let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, name)]).await?;
        while !dbus.name_has_owner(name.try_into()?).await? {
            if owners.next().await.is_none() {
                return Err(anyhow!("IME bus disconnected during startup"));
            }
        }
    }

    // fcitx5 Controller proxy
    info!("IME: connecting to fcitx5 InputMethod...");
    let controller = match FcitxInputMethodProxy::new(&connection).await {
        Ok(c) => {
            info!("IME: fcitx5 InputMethod proxy connected");
            c
        }
        Err(e) => {
            let _ = ready_tx.send(Err(anyhow!(
                "Failed to connect to fcitx5 InputMethod (is fcitx5 running?): {}",
                e
            )));
            return Ok(());
        }
    };

    // Create InputContext
    let args = vec![("program".to_string(), "bcon".to_string())];

    let (ic_path, _) = match controller.create_input_context(args).await {
        Ok(result) => result,
        Err(e) => {
            let _ = ready_tx.send(Err(anyhow!("Failed to create InputContext: {}", e)));
            return Ok(());
        }
    };

    debug!("InputContext path: {}", ic_path);

    // Create InputContext proxy
    let ic = match FcitxInputContextProxy::builder(&connection)
        .path(ic_path)?
        .build()
        .await
    {
        Ok(ic) => ic,
        Err(e) => {
            let _ = ready_tx.send(Err(anyhow!("Failed to create InputContext proxy: {}", e)));
            return Ok(());
        }
    };

    // Declare preedit + ClientSideInputPanel support
    // bit 1 = preedit, bit 39 = ClientSideInputPanel
    if let Err(e) = ic.set_capability(0x2 | (1u64 << 39)).await {
        warn!("SetCapability failed (continuing): {}", e);
    }

    // Get signal streams
    // One stream keeps the wire order. A preedit that follows a commit must
    // not be processed first, or the commit would erase it.
    let mut signals = ic.inner().receive_all_signals().await?;
    // The private bus outlives the daemon, so an idle connection stays open.
    // Input contexts die with their owner, even if fcitx5 was replaced.
    let mut owner = ic.inner().receive_owner_changed().await?;

    // Notify connection success
    if ready_tx.send(Ok(())).is_err() {
        return Ok(());
    }
    info!("fcitx5 IME thread started");

    // Keep discovery and loading off the key path. A shared daemon may
    // have Mozc installed even when this group never uses it.
    let preload_connection = connection.clone();
    tokio::spawn(async move {
        if let Err(e) = preload_group_mozc(&preload_connection).await {
            log::debug!("Skipping Mozc preload: {e}");
        }
    });

    let trace_latency = std::env::var_os("BCON_LATENCY").is_some_and(|v| v != "0");
    let mut unhandled_keys = std::collections::HashSet::new();
    loop {
        // Do not let a slow but responsive daemon grow the input backlog
        // indefinitely. The disconnect path returns queued keys in order.
        if key_rx.len() == key_rx.max_capacity() {
            warn!("IME key queue saturated, returning pending keys");
            break;
        }
        tokio::select! {
            biased;
            changed = focused.changed() => {
                if changed.is_err() { break; }
                let active = *focused.borrow_and_update();
                // Focus calls share the key dispatch loop. A stalled reply
                // must not prevent the key timeout from ever starting.
                let start = trace_latency.then(std::time::Instant::now);
                let result = tokio::time::timeout(IME_REPLY_TIMEOUT, async {
                    if active { ic.focus_in().await } else { ic.focus_out().await }
                }).await;
                if let Some(start) = start {
                    info!("IME focus active={active}: {} us", start.elapsed().as_micros());
                }
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => { warn!("IME focus update failed: {e}"); break; }
                    Err(_) => { warn!("IME focus update timed out"); break; }
                }
            }
            Some(signal) = signals.next() => event_tx.forward(Some(signal), &mut signals),
            _ = owner.next() => {
                info!("fcitx5 left the bus");
                break;
            }

            // Key event from main thread
            key = key_rx.recv() => {
                let Some(mut key_event) = key else { break };

                let start = (trace_latency && key_event.action == KeyAction::Press)
                    .then(std::time::Instant::now);
                // A hung fcitx5 would otherwise fill the key queue and stall
                // all input, VT switching included. Treat it as a lost
                // connection so keys go to the terminal and bcon reconnects.
                let reply = tokio::time::timeout(IME_REPLY_TIMEOUT, ic.process_key_event(
                    key_event.keysym,
                    // The D-Bus frontend expects an XKB hardware keycode.
                    key_event.keycode.saturating_add(8),
                    key_event.xkb_state,
                    !key_event.is_press,
                    0, // time
                )).await.unwrap_or_else(|_| Err(zbus::Error::Failure("fcitx5 did not answer".into())));
                // Fcitx sends the text a key committed before its reply. The
                // stream already holds those signals. Deliver them first.
                event_tx.forward(None, &mut signals);
                match reply {
                    Ok(handled) => {
                        let elapsed = start.map(|at| at.elapsed());
                        if forward_unhandled(&mut unhandled_keys, &mut key_event, handled) {
                            let _ = event_tx.send(ImeEvent::UnhandledKey(key_event));
                        }
                        if let Some(elapsed) = elapsed {
                            info!("IME round trip: {} us", elapsed.as_micros());
                        }
                    }
                    Err(e) => {
                        warn!("ProcessKeyEvent error: {e}");
                        if forward_unhandled(&mut unhandled_keys, &mut key_event, false) {
                            let _ = event_tx.send(ImeEvent::UnhandledKey(key_event));
                        }
                        break;
                    }
                }
            }

            // All channels closed
            else => {
                info!("IME event loop terminated");
                break;
            }
        }
    }

    // Return queued physical keys in order on both focus and key failures.
    key_rx.close();
    while let Some(mut key) = key_rx.recv().await {
        if forward_unhandled(&mut unhandled_keys, &mut key, false) {
            let _ = event_tx.send(ImeEvent::UnhandledKey(key));
        }
    }
    Ok(())
}

/// Longest wait for a focus or key reply from fcitx5.
const IME_REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

// Required to use next() on zbus SignalStream
use futures_util::{FutureExt, StreamExt};

#[cfg(test)]
mod launcher_tests {
    use super::*;
    use std::io::{ErrorKind, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    #[test]
    #[cfg(target_os = "linux")]
    fn private_launcher_reaps_unresponsive_daemons() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        use std::process::{Command, Stdio};
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        std::fs::create_dir_all(dir.join(".config/fcitx5"))?;
        std::fs::write(dir.join(".config/fcitx5/profile"), "")?;
        let _socket = UnixListener::bind(dir.join("bus"))?;
        // A package build may supply sh and coreutils only on PATH.
        let path = std::env::var_os("PATH").unwrap();
        let sh = std::env::split_paths(&path).map(|dir| dir.join("sh"))
            .find(|p| p.is_absolute() && p.is_file()
                && nix::unistd::access(p, nix::unistd::AccessFlags::X_OK).is_ok())
            .expect("sh on PATH");
        let stub = format!("#!{}\ntrap '' TERM\necho $$ > \"$0.pid\"\nexec sleep 5\n", sh.display());
        for name in ["fcitx5", "dbus-daemon"] {
            let script = dir.join(name);
            std::fs::write(&script, &stub)?;
            std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700))?;
        }
        let mut child = Command::new(sh)
            .args(["-c", include_str!("start-user-ime.sh"), "test"])
            .arg(dir).arg(nix::unistd::Uid::effective().to_string())
            .env("PATH", std::env::join_paths(std::iter::once(dir.to_owned()).chain(std::env::split_paths(&path)))?)
            .env("HOME", dir)
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/bus", dir.display()))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        wait_for_launcher(child.stdout.take().unwrap(), Duration::from_secs(2))?;
        for _ in 0..100 {
            if dir.join("fcitx5.pid").exists() && dir.join("dbus-daemon.pid").exists() { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let now = std::time::Instant::now();
        drop(child.stdin.take());
        child.wait()?;
        assert!(now.elapsed() < Duration::from_secs(2));
        for name in ["fcitx5", "dbus-daemon"] {
            let pid = std::fs::read_to_string(dir.join(format!("{name}.pid")))?;
            assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
        }
        Ok(())
    }

    struct OrderedFcitx;

    #[zbus::interface(name = "org.fcitx.Fcitx.InputMethod1")]
    impl OrderedFcitx {
        fn create_input_context(&self, _args: Vec<(String, String)>) -> (zbus::zvariant::OwnedObjectPath, Vec<u8>) {
            (zbus::zvariant::ObjectPath::try_from("/ic").unwrap().into(), vec![])
        }
    }

    struct OrderedContext;

    #[zbus::interface(name = "org.fcitx.Fcitx.InputContext1")]
    impl OrderedContext {
        fn set_capability(&self, _cap: u64) {}
        fn focus_in(&self) {}
        fn focus_out(&self) {}

        /// Space ends the composition and reaches the application. Other keys
        /// commit the conversion and start the next composition.
        async fn process_key_event(
            &self, keysym: u32, _keycode: u32, _state: u32, _release: bool, _time: u32,
            #[zbus(signal_context)] ctx: zbus::SignalContext<'_>,
        ) -> bool {
            Self::commit_string(&ctx, "done").await.unwrap();
            if keysym == 0x20 { return false; }
            Self::update_formatted_preedit(&ctx, vec![("next".into(), 0)], 4).await.unwrap();
            true
        }

        #[zbus(signal)]
        async fn commit_string(ctx: &zbus::SignalContext<'_>, text: &str) -> zbus::Result<()>;
        #[zbus(signal)]
        async fn update_formatted_preedit(ctx: &zbus::SignalContext<'_>, preedit: Vec<(String, i32)>, cursor: i32) -> zbus::Result<()>;
    }

    #[cfg(target_os = "linux")]
    struct TestBus(std::process::Child);

    #[cfg(target_os = "linux")]
    impl Drop for TestBus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(target_os = "linux")]
    type FakeFcitx = (TestBus, String, tokio::sync::oneshot::Sender<()>, std::thread::JoinHandle<()>);

    /// Serve the mock input method on a private bus until `stop` is sent.
    /// None without dbus-daemon, as in bare build containers.
    #[cfg(target_os = "linux")]
    fn fake_fcitx() -> Result<Option<FakeFcitx>> {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        // Keep the session bus from activating the host's real fcitx5
        // when the mock exits and a client attempts to reconnect.
        let config = tempfile::NamedTempFile::new()?;
        std::fs::write(config.path(), r#"<busconfig>
            <type>session</type>
            <listen>unix:tmpdir=/tmp</listen>
            <policy context="default">
                <allow own="*"/>
                <allow send_destination="*"/>
                <allow receive_sender="*"/>
            </policy>
        </busconfig>"#)?;
        let daemon = Command::new("dbus-daemon")
            .arg("--config-file").arg(config.path())
            .args(["--nofork", "--print-address"])
            .stdout(Stdio::piped()).spawn();
        if daemon.as_ref().is_err_and(|e| e.kind() == ErrorKind::NotFound) { return Ok(None); }
        let mut daemon = TestBus(daemon?);
        let mut address = String::new();
        std::io::BufReader::new(daemon.0.stdout.take().unwrap()).read_line(&mut address)?;
        let address = address.trim().to_owned();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (ready, started) = mpsc::channel();
        let server_address = address.clone();
        let server = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
                let _server = zbus::connection::Builder::address(server_address.as_str()).unwrap()
                    .serve_at("/org/freedesktop/portal/inputmethod", OrderedFcitx).unwrap()
                    .serve_at("/ic", OrderedContext).unwrap()
                    .name("org.fcitx.Fcitx5").unwrap()
                    .build().await.unwrap();
                ready.send(()).unwrap();
                let _ = stopped.await;
            });
        });
        started.recv_timeout(Duration::from_secs(5))?;
        Ok(Some((daemon, address, stop, server)))
    }

    /// Fcitx sends the signals caused by a key before its reply. A new preedit
    /// must not be erased by the preceding commit, and an unhandled key must
    /// not overtake the text it committed.
    #[test]
    #[cfg(target_os = "linux")]
    fn events_keep_the_order_sent_by_the_input_method() -> Result<()> {
        let Some((_daemon, address, stop, server)) = fake_fcitx()? else { return Ok(()) };
        let client = ImeClient::try_new(Endpoint { address, launching: false })?;
        let mut misordered = [0, 0];
        for round in 0..100 {
            let space = round % 2 == 1;
            assert!(client.send_key(&RawKeyEvent {
                alternate: None,
                keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
                keysym: if space { 0x20 } else { b'k' as u32 }, keycode: 57, xkb_state: 0, locks: 0, utf8: " ".into(),
                is_press: true, action: KeyAction::Press, time_usec: 0,
                mods_shift: false, mods_ctrl: false, mods_alt: false,
            }));
            let mut order = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while order.len() < 2 {
                assert!(std::time::Instant::now() < deadline, "missing IME events: {order:?}");
                let mut poll = [crate::read_pollfd(client.wake_fd())];
                crate::wait_for_activity(&mut poll, deadline);
                order.extend(client.poll_events().map(|event| match event {
                    ImeEvent::Commit(_) => "commit",
                    ImeEvent::Preedit { .. } => "preedit",
                    ImeEvent::UnhandledKey(_) => "key",
                    _ => "other",
                }));
            }
            if order != ["commit", if space { "key" } else { "preedit" }] { misordered[space as usize] += 1; }
        }
        drop(client);
        let _ = stop.send(());
        server.join().unwrap();
        assert_eq!(misordered, [0, 0], "misordered [preedit, unhandled key] out of 50 each");
        Ok(())
    }

    /// A private bus outlives fcitx5. Every idle pane must notice the exit,
    /// or its open connection keeps bcon from restarting the input method.
    #[test]
    #[cfg(target_os = "linux")]
    fn idle_clients_disconnect_when_fcitx_exits() -> Result<()> {
        let Some((_daemon, address, stop, server)) = fake_fcitx()? else { return Ok(()) };
        let early = PendingClient::prepare_session(address.clone())?;
        early.ready.recv_timeout(Duration::from_secs(5))??;
        let prepared = early.client;
        assert!(!*prepared.focus.borrow());
        let connect = || ImeClient::try_new(Endpoint { address: address.clone(), launching: false });
        let clients = [prepared, connect()?];
        std::thread::sleep(Duration::from_millis(200));
        assert!(clients.iter().all(|c| !c.disconnected()));
        let _ = stop.send(());
        server.join().unwrap();
        assert!(connect().is_err());
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !clients.iter().all(|c| c.disconnected()) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let gone = clients.each_ref().map(|c| c.disconnected());
        assert_eq!(gone, [true, true]);
        Ok(())
    }

    #[test]
    fn startup_only_adopts_a_ready_input_context() -> Result<()> {
        let (_, client) = test_client()?;
        let (tx, ready) = mpsc::channel();
        assert!(PendingClient { client, ready }.into_ready().is_none());
        assert!(tx.send(Ok(())).is_err());

        let (_, client) = test_client()?;
        let (tx, ready) = mpsc::channel();
        tx.send(Ok(()))?;
        let prepared = PendingClient { client, ready }.into_ready().unwrap();
        assert!(!*prepared.focus.borrow());
        Ok(())
    }

    #[test]
    fn a_failed_start_reports_its_reason() {
        let endpoint = Endpoint { address: "no address".into(), launching: false };
        let Err(e) = ImeClient::try_new(endpoint) else { panic!("connected to nothing") };
        assert!(!e.to_string().contains("setup ended"), "{e}");
    }

    /// Separate wakeups could put the parts of one update in two frames.
    #[test]
    fn signals_that_arrived_together_wake_the_main_thread_once() -> Result<()> {
        let (events, client) = test_client()?;
        let signal = |text: &str| {
            zbus::Message::signal("/ic", "org.fcitx.Fcitx.InputContext1", "CommitString")?.build(&text)
        };
        let mut waiting = vec![signal("b")?, signal("c")?].into_iter();
        let mut early = false;
        let mut signals = futures_util::stream::poll_fn(|_| {
            early |= events.notified.load(Ordering::Acquire);
            waiting.next().map_or(std::task::Poll::Pending, |signal| std::task::Poll::Ready(Some(signal)))
        });
        events.forward(Some(signal("a")?), &mut signals);
        assert!(!early, "woke before the last signal");
        assert!(events.notified.load(Ordering::Acquire));
        let texts: Vec<_> = client.poll_events().map(|event| match event {
            ImeEvent::Commit(text) => text,
            _ => panic!("not a commit"),
        }).collect();
        assert_eq!(texts, ["a", "b", "c"]);
        Ok(())
    }

    fn test_client() -> Result<(EventSender, ImeClient)> {
        let (events, event_rx) = mpsc::channel();
        let (wake, signal) = UnixStream::pair()?;
        signal.set_nonblocking(true)?;
        let notified = Arc::new(AtomicBool::new(false));
        let event_tx = EventSender { events, wake: signal, notified: notified.clone() };
        wake.set_nonblocking(true)?;
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let client = ImeClient {
            event_rx,
            notified,
            wake,
            focus: tokio::sync::watch::channel(false).0,
            key_tx: tokio::sync::mpsc::channel(1).0,
            last_focus: std::cell::Cell::new(false),
            _cancel: cancel,
            thread: std::thread::spawn(move || { let _ = cancelled.blocking_recv(); }),
        };
        Ok((event_tx, client))
    }

    #[test]
    fn focus_changes_notify_once_per_transition() -> Result<()> {
        let (_, client) = test_client()?;
        let mut receiver = client.focus.subscribe();
        client.set_focus(false);
        assert!(!receiver.has_changed()?);
        for active in [true, false, true] {
            client.set_focus(active);
            assert!(receiver.has_changed()?);
            assert_eq!(*receiver.borrow_and_update(), active);
            client.set_focus(active);
            assert!(!receiver.has_changed()?);
        }
        Ok(())
    }

    #[test]
    fn one_wakeup_per_batch_preserves_order_and_rearms() -> Result<()> {
        let (tx, client) = test_client()?;
        let mut poll = [crate::read_pollfd(client.wake_fd())];
        for count in [1024, 1, 2] {
            for n in 0..count {
                tx.send(ImeEvent::Commit(n.to_string())).unwrap();
            }
            crate::wait_for_activity(&mut poll, std::time::Instant::now() + Duration::from_secs(1));
            assert_ne!(poll[0].revents & libc::POLLIN, 0);
            let mut bytes: libc::c_int = 0;
            // The live client owns this socket and bytes is a writable int.
            let status = unsafe { libc::ioctl(client.wake_fd(), libc::FIONREAD, &mut bytes) };
            assert_eq!(status, 0);
            assert_eq!(bytes, 1);
            let mut batch = client.poll_events();
            for n in 0..count {
                assert!(matches!(batch.next(), Some(ImeEvent::Commit(s)) if s == n.to_string()));
            }
            assert!(batch.next().is_none());
            assert!(!crate::terminal::pty::fd_has_unread_bytes(client.wake_fd()));
        }
        Ok(())
    }

    #[test]
    fn polling_between_publication_and_wakeup_does_not_lose_the_next_batch() -> Result<()> {
        use std::io::Write;
        let (tx, client) = test_client()?;
        tx.events.send(ImeEvent::Commit("a".into())).unwrap();
        tx.notified.store(true, Ordering::Release);
        assert_eq!(client.poll_events().count(), 1);
        assert!(tx.notified.load(Ordering::Acquire));

        (&tx.wake).write_all(&[1])?;
        tx.send(ImeEvent::Commit("b".into())).unwrap();
        assert!(matches!(client.poll_events().next(), Some(ImeEvent::Commit(s)) if s == "b"));
        assert!(!tx.notified.load(Ordering::Acquire));
        assert!(!crate::terminal::pty::fd_has_unread_bytes(client.wake_fd()));
        Ok(())
    }

    #[test]
    fn physical_key_does_not_authorize_a_later_ime_commit() -> Result<()> {
        let (event_tx, client) = test_client()?;
        let mut state = PaneIme { client: Some(client), ..Default::default() };
        let mut term = crate::terminal::Terminal::for_test(10, 3);
        // A root session without a logged-in owner cannot accept generated text.
        event_tx.send(ImeEvent::UnhandledKey(RawKeyEvent {
            alternate: None,
            keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            keysym: b'a' as u32, keycode: 30, xkb_state: 0, locks: 0, utf8: "a".into(),
            is_press: true, action: KeyAction::Press, time_usec: 0,
            mods_shift: false, mods_ctrl: false, mods_alt: false,
        })).unwrap();
        event_tx.send(ImeEvent::Commit("generated".into())).unwrap();
        let (_, wrote_commit) = crate::apply_ime_events(&mut term, &mut state, true, true, false);
        assert!(!wrote_commit);
        assert!(state.client.is_none());
        Ok(())
    }

    #[test]
    fn launcher_requires_a_complete_readiness_message_before_deadline() {
        let (rx, mut tx) = UnixStream::pair().unwrap();
        tx.write_all(b"rea").unwrap();
        assert_eq!(
            wait_for_launcher(rx, Duration::from_millis(20))
                .unwrap_err()
                .kind(),
            ErrorKind::TimedOut
        );
        let (rx, mut tx) = UnixStream::pair().unwrap();
        tx.write_all(b"ready\n").unwrap();
        drop(tx);
        wait_for_launcher(rx, Duration::from_secs(1)).unwrap();
    }
}
