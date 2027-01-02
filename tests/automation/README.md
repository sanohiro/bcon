# Real-VT application testing

## Alacritty reference recordings

Run `python3 tests/automation/alacritty_ref.py --checkout /path/to/alacritty`
as an ordinary user with Python 3.11+ and the bcon build dependencies.
The tool builds a temporary copy of bcon and compares visible cells
after replaying the same recording in blocks and one byte at a time.
Set an absolute `CARGO_TARGET_DIR` to reuse the build across runs.
A chunk-dependent result fails the run. Differences with Alacritty are
reported for review since the two terminals intentionally differ.
See the [pinned revision and probe commands](../../docs/alacritty-probes.ja.md)
and [expected differences](../../docs/alacritty-vt.ja.md).

## Kitty comparison

After preparing the [GUI guest](#comparing-terminals-in-the-background),
run `python3 tests/automation/qemu/vt_audit.py --reference kitty` to include
graphics, text sizing, color and pointer queries. The audit disables Kitty
shortcuts so key sequences reach the worker. Regular comparisons retain them.
The guest uses Debian's kitty by default. Set `BCON_COMPARE_KITTY_TXZ` to
the path of a verified official Linux x86-64 archive to test a different
version in disposable guests. The comparison records its SHA-256 digest.
The touchpad samples include both the first report and the first report
matching the direction of the current gesture.

Run `python3 tests/automation/kitty_indexed.py` on the host to measure
indexed image refresh costs with used and unused palette entries.
See the [results](../../docs/kitty-terminal.ja.md) and
[pinned archive and commands](../../docs/kitty-terminal-probes.ja.md).

## foot comparison

After [preparing the GUI guest](#comparing-terminals-in-the-background),
run `python3 tests/automation/qemu/vt_audit.py --reference foot` to compare
the common 211 probes and 33 additional cases. They cover mode changes,
visibility, selection colors, OSC 66, pointer queries, keypad input and
wheel delivery on the alternate screen. Run
`python3 tests/automation/qemu/foot_pixels.py` to compare Sixel overwrites
and partial scrolling against full redraws.

Both tests and `compare --term foot` use the Debian package by default.
To test a local release build of foot 1.29.0, set `BCON_COMPARE_FOOT_BUILD`
to a guest-compatible Meson build directory containing `foot`, `f/foot`
and `f/foot-direct`. The binaries and terminfo entries are used only in
disposable guests. See the [results](../../docs/foot-terminal.ja.md)
and [build and replay commands](../../docs/foot-terminal-probes.ja.md).

## Ghostty comparison

Prepare the [GUI guest](#comparing-terminals-in-the-background) first.
Run `python3 tests/automation/qemu/vt_audit.py` to compare terminal replies,
cursor positions and keyboard input. The script prints differences and saves
both JSON files in the directory it prints. Differences need manual review.
Use `--pty` only in a disposable terminal since the probes clear the screen
and change modes.

Run `python3 tests/automation/ghostty_history.py` separately on the host to
measure bcon search and copy costs in a temporary source tree.
See the [measurements](../../docs/ghostty.ja.md) and
[probe details](../../docs/ghostty-probes.ja.md).

## RPM guests

Run one command per distribution from the repository root. Use the same QEMU
prerequisites as the Debian tests, Python 3.11+ with Pillow and either Ubuntu
24.04 with GCC, libc6-dev, rpm, createrepo-c and GnuPG or Docker with BuildKit.

```sh
tests/automation/qemu/test rpm fedora
tests/automation/qemu/test rpm leap
tests/automation/qemu/test rpm tumbleweed
```

The first run downloads the x86_64 cloud image and provisions a networked
overlay. It installs bcon with weak dependencies disabled and checks keyboard
input through a real VT before adding IMEs, extra fonts or test applications.
Only tar and kbd are requested first for the test harness. Each subsequent run
uses a fresh offline overlay of the cached guest.
Remove the corresponding `work/rpm/<distro>/cache` to provision again after a
dependency change. Tumbleweed snapshots change. Remove the cached cloud image
as well to download a new snapshot.

The harness builds a prerelease and two stable RPMs with a disposable
signing key. The guest runs the repository installer against a local copy of
the signed repository, installs, upgrades, removes and reinstalls bcon. The
test checks the SELinux labels and root-only login helper mode after installation and upgrade and verifies
policy removal on uninstall. With SELinux enforcing, it starts the packaged
`bcon@tty2` service, authenticates at the prompt, runs `id -u` in the shell,
checks the UID, output file owner, active seat0 session on VT2 and Kitty image transfers, then logs out.
It repeats the login test
with Japanese input, commits a candidate and logs in again on the same
service. A separate test exercises the regular getty and login profile.
The remaining checks use the installed binary
and the same screen assertions as the Debian suite. Look in
`work/rpm/<distro>/` for screenshots and logs. No repository is published.

For the isolated COLRv1 test, point `BCON_COLRV1_FONT` at Noto-COLRv1.ttf and
run `cargo test --locked --bin bcon colrv1_emoji_and_sequences -- --ignored`.
CI tests a pinned font. Fedora exercises the distribution font.

For the fallback test, set `BCON_CBDT_FONT` to a full NotoColorEmoji.ttf
and run `cargo test --locked --bin bcon complete_emoji_precedes_component_fallback -- --ignored`.
The test removes the 👩‍💻 bitmap from the primary strike index in memory,
keeps the individual components and opens a second copy on demand.
It also checks the complete primary, cache reuse, atlas exhaustion and resize.

To check fallback beyond the built-in family list, give the test process an
isolated fontconfig configuration. Use the same absolute `BCON_CBDT_FONT`
path as above. The scan rule changes the family reported by fontconfig
without modifying the font file.

```sh
fixture=$(mktemp -d)
mkdir "$fixture/fonts" "$fixture/cache"
ln -s "$BCON_CBDT_FONT" "$fixture/fonts/fixture.ttf"
cat >"$fixture/fonts.conf" <<EOF
<fontconfig>
  <dir>$fixture/fonts</dir>
  <cachedir>$fixture/cache</cachedir>
  <match target="scan">
    <edit name="family" mode="assign_replace"><string>Fixture Color</string></edit>
    <edit name="fullname" mode="assign_replace"><string>Fixture Color</string></edit>
  </match>
</fontconfig>
EOF
FONTCONFIG_FILE="$fixture/fonts.conf" cargo test --locked --bin bcon \
    emoji_fallback_discovers_an_unlisted_family -- --ignored
```

## Arch Linux and AUR

Run `tests/automation/qemu/test arch` on an x86_64 host with the QEMU
prerequisites below, Python 3.11+, Pillow, genisoimage and the bcon build
dependencies. This test uses the external [bcon AUR package](https://aur.archlinux.org/packages/bcon).
It never publishes packages or runs makepkg on the host.

The first run downloads the Arch cloud image, verifies its checksum, and
builds the reviewed AUR revision as an ordinary user inside a networked VM.
It checks for Mesa and fc-cache before installing the optional fonts, IME
and test tools. Each run boots two independent offline overlays.

- `work/arch/aur/` tests the installed package with its original system
  configuration, then enables Japanese input in that file. The 1.7.1-1
  desktop wrapper still names /usr/local/bin/bcon. The test reports this
  known issue and uses the installed bcon directly for the getty login.
  Three reproduced rendering failures are reported as `XFAIL` only when
  the observed frame matches the pinned version's known behavior. These
  are a 32×24 Kitty image stretched to 40×40, clipped IME composition at
  column 99 and missing Chafa output after a successful Sixel decode.
  Deletion, committed text and the rest of each test still run. Unexpected
  failures stop that variant and make the command fail.
- `work/arch/checkout/` tests the current release build and session files
  with the AUR install paths. The first service login checks Kitty image
  transfers. The getty test invokes bcon-session to check
  that it launches the sibling binary. This exercises the wrapper on a VT.
  GDM and SDDM are outside the scope of this test. All rendering checks
  are mandatory on the checkout.

Both runs exercise service login, logout, reauthentication, Japanese
conversion and the application screen checks. Inspect the screenshots and
service journal in each directory. To update the AUR revision, review the
PKGBUILD and update the commit and checksums in `qemu/arch_guest.py`.
To refresh the rolling OS image, remove the cached cloud image and
`work/arch/cache-<revision>` before running the test again.

## Native AArch64 Linux

In an ARM64 Linux guest, including Parallels on Apple silicon, install
the [build dependencies](../../docs/installation.md) and run the following
from the repository root.

```sh
uname -m
cargo test --locked --release --bin bcon
```

Check that the architecture is `aarch64` and that
`neon::wide_blocks_leave_unaccepted_groups_untouched` appears in the
results. The regular RGB expansion, channel shuffle, printable prefix
and wide decoder tests also exercise NEON on supported CPUs. No tuning
flags are needed. For performance comparisons use the same guest, display
size, font and renderer for both builds. Exercise long ASCII and Japanese
listings, Kitty images and mpv playback on a Linux VT. Record which
renderer and KMS layout were selected. A virtual GPU without direct
scanout will exercise the GL fallback.

## Shared memory after console login

Log in as a regular user on a bcon VT with the default settings and run
`python3 tests/automation/kitty-shm-login.py`. It checks a batch of inline, zlib, file, temporary file, shared memory and feature queries before DA1, casty's PNG probe,
invalid size rejection, successful RGB transfer, files and symlinks, temporary
file cleanup and a missing object. To test ownership, pass the path to a
disposable, readable three-byte file in `/dev/shm` owned by another user.
An optional second path can point to a root-only three-byte fixture.
A successful test leaves both files intact. Remove them afterwards.

Run `tests/automation/qemu/test media-soak --cycles 10` for repeated
mpv and casty interactions in a single release build on KVM. Each cycle
checks video stepping, still image changes, browser form submission,
history and return to a clean console. The VM directory contains
`memory.jsonl` with bcon RSS, PSS, per-mapping totals, peak RSS in KiB
and file descriptor counts during use and after exit. `elapsed_s` counts
seconds since the start of sampling. Screenshots show
the last cycle. Compare the trend after warm-up since memory retained by
the allocator or graphics driver can outlive individual applications.

Run `tests/automation/qemu/test console-media` to test the supplied
`bcon@tty2` service in a disposable Debian guest without a system config.
It logs in as a regular user, verifies that the PTY login on seat0 follows
VT switches and disappears on logout, checks Caps Lock LEDs on the original
keyboard and a hotplugged USB keyboard, checks the image transfers and ownership
boundaries above, saves a screenshot, requests an OSC 52 paste after Ctrl+V,
verifies the pixels of two RGB frames and checks that a malformed reload
keeps an explicit restriction. Logout must terminate the image helper. The test also sends an out-of-date
acquisition signal on another VT, closes the last pane and tab at the login
prompt and stops the service from another VT.

Run `tests/automation/qemu/test console-session` to repeat the media checks
without changing any shell profiles. If the disposable Debian amd64 guest
lacks `login --shell`, this test downloads a pinned Debian util-linux 2.42.4
package, verifies its SHA-256 digest and copies only the login executable
into the VM overlay. The host and guest PAM configuration stay untouched.
The regular console-media run uses the guest's installed login. Check independent PTYs,
session leaders and process groups in a single logind scope. Close the tab
and the original pane, run the media probes in the remaining pane, then
log in again, enable the IME and request administrative termination of the
new session. Check that the private Fcitx5 process exits promptly.

Run `tests/automation/qemu/test console-recovery CASE` on a KVM host.
Each invocation uses a fresh overlay (Debian with 16 MiB VGA by default, Virtio VGA for `cursor` and `fedora`), checks QMP
for KVM and installs the checkout's release build and service templates.
Keep these fault tests inside the guest.

| CASE | Check |
|---|---|
| `fedora` | Use the Fedora 45 cache from the RPM suite (`work/rpm/fedora/cache`). Repeat the crash test with the distribution’s kmscon service and verify interactive login. |
| `prompt-crash` | Kill only the login child 15 times. Check three groups of five rapid failures and authenticate through getty. |
| `prompt` | Run the username reader on a PTY with private guest mount and hostname namespaces. Check unavailable login, manual retry, hostname suppression and repeated line cancellation. |
| `banner` | Compare literal text with merged issue fragments on tty2. Check masked and shadowed entries, OS identity and VT number after EOF. |
| `crash` | Kill three successive service processes after the login prompt starts and verify a real getty login on the same VT. |
| `missing-autovt`, `masked-autovt`, `provider-failure` | Remove the alias, mask one instance or simulate a provider with its own getty handoff. Only the masked case must leave the VT without a login. |
| `fallback`, `oom` | Stop normally, force rapid exits or a 1 MiB service limit, then authenticate through the native getty on the same VT. |
| `getty`, `auth`, `shared-auth` | Compare seven login policies on Debian. Check service liveness, account-specific login journal entries and prompt state for denied or restricted sessions, and verify seat membership for successful shells. Frames are saved for visual review. |
| `direct`, `direct-crash`, `exec-crash` | End a rootless process with SIGTERM or SIGKILL and check terminal settings and input in the original shell. Kill an exec-launched instance and verify a fresh getty login. |
| `logind` | Restart logind during rootless use and log in again through getty. |
| `limits` | Fail a split with EMFILE, fill a private tmpfs and check the original shell and VT input isolation. |
| `gpu` | In a temporary debug build, switch VTs just before a real page flip. Check that losing DRM master during the switch skips display recovery while a foreground EACCES retries the frame. Inject a busy flip and compare the retried frame. Force a one-shot swap failure and write 1 MiB through the PTY while context recreation is blocked. Compare the restored frame, shell PID and keyboard input. Check SGR drags through a failed swap, the notification panel and a tab switch. |
| `cursor` | Force a failed cursor move in a temporary debug build. Verify software cursor movement and removal at the previous position. |
| `routing` | Detach a running pane and join it below and beside its neighbor. Check both shell PIDs and terminal sizes. Toggle split orientation twice and verify the PTY, dimensions and resize pointer. Check that a two-part config save takes effect on close. Test idle hiding across a drag, wheel input and atomic config replacement. Switch PTYs twice with the previous pane binding. Check that shortcuts leave the pointer visible and a held key sends one character with repeat disabled. Check OSC 22 pointer shapes across a modal panel and a drag between panes. Reveal a hidden pointer with a stationary wheel, check DEC 1003 hover reports and keyboard focus in separate panes, click a divider and drag across the split. Check the resize pointer and guide, cancel with Escape, commit a new PTY width on release and double-click to restore equal sizes. Check a second button and the wheel before releasing the last button. Unplug the last pointing device and reconnect a USB tablet without moving it. |
| `tabs` | Reorder by keyboard and drag, cancel a drop and verify the focused PTY and neighbor order. Fill the strip with long OSC titles and check a joined color emoji. Check the first and last active indicators and PTYs, scroll at the edge and back, carry fractional horizontal wheel steps across a tab switch, and release an application drag over the bar. Close the first tab and verify the next key reaches the most recently used surviving PTY. Hold both tab shortcuts at the ends, then tap to wrap. |
| `pointer` | Verify that a swipe or pinch during a drag cannot switch tabs or resize the font. Check that a vertical swipe turning sideways keeps the tab. Use uinput to interrupt swipes and pinches by unplug, focus change, VT switch and sleep. Leave the VT again while it resumes and check that every release request is answered. Check concurrent devices, distinct SGR pixel positions during a drag, partial high-resolution wheel steps across device changes and pauses, local double clicks, interrupted and fourth clicks and recovery of a lost release after 8192 motion reports with the guest process stopped. |
| `soak` | Use the same verified login package as console-session. Record RSS, thread and FD counts after each logout and fail on zombies, PTY sessions or restarts. |

The login soak saves each completed cycle in `soak.tsv` and the service
journal in `bcon.log`. Both login and media soaks check the log for DRM
page flip timeouts, including cases where a modeset restored the image.

For a day of repeated logins, use
`tests/automation/qemu/test console-recovery soak --cycles 1000 --interval 86.4`.
The interval is in seconds between scheduled cycle starts. Each cycle
prints 1,000 lines, creates ten short-lived panes with Sixel output and
logs out. Every fifth cycle switches VTs. Run sleep, keyboard hotplug and
IME checks separately. The default three cycles have no added idle time.

Run `tests/automation/qemu/test console-sleep` on a KVM host with the
prepared Debian guest. This test suspends only the disposable guests. It
uses Q35, Standard VGA with 16 MiB and a rootless login on tty2. It checks
s2idle and ACPI S3 on the active console, then S3 on tty3 in a fresh VM.
The test checks the guest kernel log, QMP suspension for S3, foreground
VT, static pixels before input and exact key delivery. The center 10×10
pixels can contain the software mouse pointer and are excluded. The
s2idle case uses the guest RTC and an emulated ACPI power button. Inspect
the serial log, bcon.log and PNGs in the printed artifact folder on failure.

## Headless QEMU regression tests

Run `tests/automation/qemu/test console-input` after preparing the Debian
guest. In the disposable guest, it substitutes a temporary autovt provider
and checks that starting bcon stops it on the same VT. It also adjusts the
login timeout, keyboard file, bcon config and udev rules. The service starts without a typing keyboard in libinput.
The test enters part of a username, waits longer than the authentication
timeout, switches VTs, attaches a USB keyboard, completes login and checks
terminal flags. It types a dead key sequence and a Compose sequence with IME
off and removes another keyboard during Shift. It checks Caps Lock in both
directions, including the VT defaults. Two guest uinput mice exercise overlapping
presses and device removal. A separate drag crosses a VT switch and must end
before FocusOut. After logout, the test checks EOF, split and tab shortcuts at
both login stages and the password timeout. This test targets the non-SELinux login path.

On an x86-64 Linux host (including WSL2), install the
[build dependencies](../../docs/installation.md) for bcon and the following tools. The host binary must run on Debian 13 amd64.
The guest uses its own VT, virtual GPU and input devices. KVM is optional.
Run these commands from the repository root.

```sh
sudo apt install qemu-system-x86 qemu-utils genisoimage openssh-client curl binutils python3-pil npm
tests/automation/qemu/test
tests/automation/qemu/test --only geometry wide-cursor unicode ime ime-edge ime-bottom split-load events mouse wheel touchpad history
tests/automation/qemu/test --only yazi lazygit zellij video lazyvim
tests/automation/qemu/test --guest-unit
```

Use `tests/automation/qemu/check` to run the short suites in sequence.
It runs Rust and fixture tests, the PTY launch benchmark, GPU checks,
history search and resize, seat ownership, app operations, six-terminal
comparisons, scroll and redraw pixel comparisons, startup,
video, mixed workloads and stage profiling. It selects D3D12 when the WSL
GPU and driver are available. For a subset, list groups in execution order,
for example `tests/automation/qemu/check unit apps functional`. Use
`--help` for group names. Set `BCON_PIXEL_BASELINE` to a reviewed
comparison directory to include RGB comparison after the functional group.
Each invocation writes logs and `status.tsv` under `work/qemu/check-*`.
It continues after a failed group, then exits nonzero if any command
failed. A successful timing command means the measurement completed.
Check the frame counts, gaps, errors and timing distributions separately.

`tests/automation/qemu/check rotation` boots fresh guests with 0°, 90°, 180°
and 270° clockwise display rotation. The portrait guests use 768×1024
scanout to keep the logical grid at 100×37. The harness rotates the
captured pixels back into logical coordinates and sends tablet events
in physical coordinates. It checks box drawing, Unicode, wide cursors,
Sixel, Kitty images, Japanese conversion and mouse selection in each guest.
It compares 24 captures per rotation with the upright guest pixel for pixel.
These include two selections on the flag candidate page and three frames from paused
mpv playback.
The split-pane captures include a search match, its removal, a preedit and
a conversion list. The guest waits for the full Mozc prediction window
before capturing the preedit.
Only the scaled joined emoji, apples and individual flag bitmaps allow one level of rounding per color channel.

Run `tests/automation/qemu/test display` to exercise two-second display shortcuts.
The 4K guest checks the automatic 24px font, PTY dimensions in safe mode,
and restoration of the original grid with and without a zoom step.
The login guest starts without a monitor and reconnects before login.
The dual-output guest forces connector state in its disposable sysfs, checks
CRTC routing in debugfs and verifies the foreground PTY size before and after
confirmation, cancellation, timeout and reconnection. During the preview it
unplugs and reconnects the original monitor, then checks that Esc restores
that output and the application receives exactly one mouse release at the
last visible pointer position. Four further guests
check short taps, repeated recovery and restoration, VT switches, screenshots,
geometry and tablet selection at 0°, 90°, 180° and 270°.

Run `tests/automation/qemu/test pointer-latency` on an idle KVM host to
measure hardware cursor updates. The test instruments a temporary release
build and uses a disposable guest. A uinput mouse generates 3,000 relative
motions at a target rate of 1,000 Hz per workload in ten balanced sweeps.
A separate check sends 250 outward motions at the right edge and expects
no cursor moves until the direction reverses. The output lists rows
written in complete 640-row batches, successful cursor moves, the age of
the latest input at ioctl completion and gaps between completions. Both
distributions use milliseconds and include p50, p95, p99 and maximum.
Guest scheduling, driver batching and logging affect the results. Compare
repeated runs on the same host. These timings exclude physical scanout.

Run `tests/automation/qemu/test display-recovery` to verify that unplugging a
preview on a three-output guest returns to its origin. The suite checks safe
mode and restore history after timeout, mouse modifiers, a custom F12 binding,
queued key and mouse input during an outage and stale pixels during
reconnection. The same-size reconnect case splits the terminal again and
checks that the existing framebuffer served both layouts. It also switches
connectors 16 times while another VT is active and verifies the final output,
mouse coordinates and key input.

Run `tests/automation/qemu/test display-profiles` to exercise all 16 pairs of
source and destination rotations on two virtual connectors. QMP captures both
scanouts. The suite checks startup with a preferred port, hotplug and manual
switching, PTY dimensions before and after confirmation, mode listing,
restoration and pointer input on both screens. Each pair checks the preview
layout and countdown, Esc rollback, IME composition and the saved PNG. Separate
cases cover a rotation-only change with an unavailable common mode, restoring
features after a same-mode safe switch and hotplug without an F12 keyboard.

Run `tests/automation/qemu/test display-stress` for additional boot and recovery
tests. The suite boots the guest's own kernel with low and high console modes,
checks resolution policies against captured frames before and after a VT switch,
and exercises Bochs VGA and virtio without EDID. The 16 MiB Bochs cases
check that automatic and explicit 1080p survive redraws, VT switches and input.
The suite also checks that short taps after resizing a pane and releasing Alt
during a hold leave the display alone.
At 270° it simulates unplugging the preview target, replacing the monitor on a
different VT and switching repeatedly. Inspect `dual/resources.tsv` in the
printed artifact directory for file descriptor counts, DRM framebuffer counts
and resident memory in KiB. Only the first two have growth assertions.

The UEFI case uses `OVMF_CODE_4M.fd` and a disposable copy of `OVMF_VARS_4M.fd`.
Set `BCON_OVMF` to their directory to require this case. Otherwise it looks in
`/usr/share/OVMF` and `work/qemu/firmware/usr/share/OVMF` and reports a skip
if firmware is unavailable. Virtual connector changes exercise kernel routing
but cannot verify physical link training or whether a monitor shows an image.

The optional `--guest-unit` run builds the Rust test binary and exercises
PTY ownership both as the tester and through login as guest root. It also
opens a libseat session on the guest VT. No host root login is involved.

The launcher automatically prepares missing images on the first run. If the
agent predates the user's addition to the kvm group, it uses `sg kvm` for this
invocation. Otherwise QEMU can fall back to TCG. Check the `kvm` field in the
result to identify the accelerator. Preparation downloads and checks the Debian generic cloud image, creates a local
SSH key and installs guest packages once. The application layer adds Noto CJK
and color emoji, Fcitx5 with Mozc, Chromium Headless Shell, casty, the editors
and CLI tools. First preparation needs network access. Application and plugin
versions can change across fresh preparations. The launcher also caches and verifies the checksum of DejaVuSansM Nerd Font Mono 3.4.0. The cached guest runs offline. Keep the ignored `work/qemu/` directory
private and in place. The base disk references the downloaded image by absolute
path. The disposable tester account has passwordless guest sudo. Run only one
preparation at a time. If using a local toolchain, the launcher can source
`work/qemu/env` to set its paths. Use the same environment for preparation.

The launcher builds the current checkout with `cargo build --locked`, strips a
copy for transfer and boots a new overlay. QEMU forwards a random loopback port
to SSH and restricts outbound networking during tests. A guest-only getty signs
in on tty2, starts rootless bcon through logind and runs `worker.py` in its PTY.
QMP injects real virtual device events and captures the virtual display.
The runner waits for visible changes, checks the foreground VT and bcon PID,
and stops on the first failure. Each run prints its own directory containing
PNG frames, serial and QEMU logs, bcon logs when available and `result.json`.
A nonzero exit means the run failed. The overlay is discarded on exit.

Open `index.html` in the run directory for an ordered gallery of the actual
frames. Click any image for the full resolution. `screen.py` checks the pinned
1024×768 display, 8 px margins and 10×20 cells. It reads selected words by
comparing cell pixels against the normal and bold alphabet and Japanese glyphs
drawn at startup. It checks line and image geometry independently. If a font
or layout changes intentionally, review the frames before adjusting a check.

| Cases | Actions and assertions |
| --- | --- |
| `paste-confirm` (opt-in) | Reload the multiline confirmation setting, verify the prompt and Esc cancellation, then check the exact confirmed bytes and bracketed paste bypass. |
| `word-search`, `path-paste` | Check whole-word highlighting, matching nested brackets and selecting a Japanese word in copy mode, single-line paste, and copying a reported directory containing delimiters. |
| `input`, `alternate`, `clipboard` | Compare a true-color strip on the display and in bcon's screenshot, type through QMP, restore the primary screen and paste OSC 52 data into search and then the application. Only the latter paste may reach the PTY. |
| `geometry`, `unicode` | Check box strokes, intersections and blank interiors, block quadrants, Japanese text and color emoji. Compare precomposed and decomposed voiced kana against the plain base. Check the color and width of a joined emoji. |
| `sized-text` | Check OSC 66 cell widths, selection colors, and exact foreground and background pixels after Linux console and FbTerm palette sequences. |
| `wide-cursor` | Check both halves of the middle kanji under a block cursor and read the Japanese text again after moving the cursor. Check the background of blank cells left by wide character insertion and deletion. Check a late emoji selector before a wide character in insert mode and restore horizontal tab stops. |
| `history` | Print 12,000 numbered lines, scroll up and back, and match all 37 displayed row numbers, Japanese text and the final bold word. Enable tracking while scrolled back, check a local click and a drag release from live text into history, then verify the reported row. Jump to an OSC 1337 bookmark at row label 11920 and return to the live view. |
| `mouse`, `wheel`, `touchpad` | Hold and release a single-cell selection without PTY output, select by dragging, paste with the middle button, scroll into history and back with the wheel and with two simulated fingers. |
| `events` | Check X10 press-only tracking, UTF-8 and decimal press/release at column 96, DEC application keypad bytes, VTE and indeterminate progress bars, SGR mouse coordinates, right button, wheel and tap-to-click, plus exact bytes from navigation, editing, function and modified keys. |
| `split-drag` | Check Alt+Shift+Arrow delivery to the PTY, cancel the swap prompt and swap panes with modifiers released and held. Jump to an OSC 777 notification by keyboard and mouse, and change pane focus during a held left click. Check that only the original pane receives the press and release. |
| `ime-search` | Compose hiragana and convert to kanji in the search bar. Recall the submitted query, check a case-insensitive regex highlight and verify only the next normal key reaches the worker. Open a second tab, verify that a background bell marks its source tab and check that the tab strip leaves search, preedit, candidates, copy status and notification controls visible. |
| `ime-search-timeout` (separate) | Suspend Fcitx5 after opening search. Verify the returned keys appear in the query and only the next key after dismissal reaches the worker. |
| `ime-timeout` (separate) | Suspend fcitx5 in the guest during a focus change and verify that queued keys reach the terminal in order before resuming the daemon. |
| `split-load` | Type in one pane while the other prints continuously. Change focus by mouse, interrupt the writer, find and clear a match in the left pane, compose Japanese in the right pane and close the split. |
| `ime-flag` | Type kokki in Mozc, page through conversions, check the British and Japanese flag glyphs in the inline selection and candidate list, then verify the committed pair of regional indicators. |
| `ime-bottom` | Check the candidate window above the last row, then enlarge the font and select the last Mozc candidate without obscuring the search bar. |
| `ime-edge` | Compose at column 99 of 100. Verify that both the hiragana and converted kanji move left enough to leave room for the caret, then check the committed line. |
| `ime`, `bash`, `zsh` | Type nihongo, verify the hiragana and converted kanji at the insertion cell, move between segments in a multi-segment Mozc conversion, verify the inline red apple and the red and green apples in the candidate list, check cancellation and commit, echo Japanese in both shells and check OSC 133 hooks on command failure. Navigate from live output to an earlier Starship prompt and back. |
| `nvim`, `lazyvim`, `emacs`, `doom` | Complete a filename, split a 62-line document, search for an off-screen target, close the split, edit, undo, compose Japanese at the insertion point, save and compare the entire file. |
| `tmux`, `nvim52` | Set the clipboard with OSC 52 through the application and check a real paste. |
| `link`, `rg`, `delta`, `eza-link` | Ctrl-click the displayed OSC 8 links and compare pasted URIs. Also check search and diff content and the full-width diff separator. |
| `tmux-panes` | Switch panes with the tmux prefix, type on each side, check the continuous divider and verify that closing the pane clears it. |
| `kitty-shm` | Run the login probe, save 32 regular file reply times in `file-replies-ns.txt`, verify the first RGB image, remove one image before delivery and check the open error, reversed colors on the next frame and cleanup. |
| `fetch-logo` | Resize the test bars with img2sixel, pass the encoded logo to fastfetch, verify the bars beside OS information and check cleanup. |
| `fastfetch`, `starship`, `eza` | Check system and terminal fields, Git branch, filenames and distinct Nerd Font icons. |
| `sixel`, `kitty`, `chafa`, `timg` | Check color order, image origin and scaled dimensions. Timg can dither pixels in the first band. The standalone Kitty case also verifies a 60×40 virtual image with omitted cell counts and a 20×12 update inside an existing 60×40 frame, followed by two edits in one synchronized update. Verify the surviving frame after deleting the middle and root frames. The Sixel case checks that a Kitty transmission with the highest 32-bit ID followed by a Kitty delete-all preserves Sixel pixels, then checks pixel shifts after character insertion and deletion and the covered area when VS16 arrives in a later frame. |
| `fetch-kitty` (opt-in) | Run `tests/automation/qemu/test --only fetch-kitty` to check the PNG logo and adjacent Debian text after Fastfetch queries the cursor position. |
| `yazi` | Inspect the preview divider, press j four times in quick succession and require both the fifth selection and its reversed image. Record the sampled blank duration, stale previews, decodes, texture uploads and time from the last key in `yazi-rapid.json`. Move to a text preview, page through 61 entries and restore the first image. Check for an old preview beneath the text. |
| `lazygit`, `btop`, `zellij` | Stage and unstage a diff and verify the Git index, filter and reset the process view, check the dividers, run commands in both sides of a split and close the right pane. |
| `mpv`, `video` | Switch images forward and back, step a paused YUV video and resume playback. Check both color regions, their seam and the empty margins. |
| `casty` | Click an input on a local page, submit a form, verify the HTTP request, go back and forward and check the displayed page colors. |
| `ucs` | Save the ucs-detect wide-character sample to `width.json`. Any difference from the guest's wcwidth tables fails the case. |

The touchpad case pauses the two fingers before the first complete
scroll step. It checks for the same 1–19 pixel shift across the grid,
including the last row, and verifies that the bottom margin stays clear.
It then completes the gesture and returns to live output.

The guest creates a temporary Linux uinput touchpad for libinput. No host
input device or host root access is needed. LazyVim uses its starter with
the Lua fuzzy matcher and online tool installation disabled. Doom uses the
Doom UI, Evil and default bindings with exit confirmation disabled.
The gallery is useful for spotting problems outside the assertions, including
decorations, transient artifacts and glyphs outside the fixtures.

To add a regression, register a name in `CASES`, add the foreground fixture to
`worker.py` and its input and assertions to `Guest.case` in `run.py`. Signal
readiness once the fixture can consume input. Assert an observable result before
returning to the green ready marker. Keep application downloads in preparation.
Software rendering is suitable for these functional checks. Measure GPU performance,
flicker and physical monitor behavior separately on hardware.

### Release regression

Run this on a KVM host before every release, after the main regression suite,
mixed workload and console recovery checks, and before Mac validation.

```bash
tests/automation/qemu/test issue58
```

This runs the [#58](https://github.com/sanohiro/bcon/issues/58) subset of
`display-stress` with a locked release build. It requires KVM and checks the
VGA memory size via QMP. Each case boots with a 1280×800 preferred mode and
`video=1920x1080`. Both `auto` and explicit `1920x1080` must show content at
1080p, survive three VT round trips and accept keyboard input. Inspect
`input.png` and `input-bcon.png` under both Bochs case directories in the
printed artifact folder. A successful initial modeset alone can miss a failed
first page flip.

## Virtual KMS tests

Run these from the repository root after preparing the application guest.
The host needs a C compiler, pkg-config and libdrm development headers
compatible with the guest. The runner builds a standalone probe on the
host and executes it only inside a fresh virtual machine. It takes DRM
master and changes the virtual display mode. The probe is independent of
the bcon executable. Use the application runner for actual terminal coverage.

```sh
tests/automation/qemu/test kms
tests/automation/qemu/test kms --virgl
tests/automation/qemu/test kms --vkms /path/to/vkms.ko
tests/automation/qemu/test --only input vt geometry unicode ime kitty sixel
```

The default interaction suite checks shared memory with bcon's default
permissions. Run `tests/automation/qemu/test --only kitty-shm` for this case
alone. `tests/automation/qemu/check shared` also runs stock mpv playback tests.

Run `tests/automation/qemu/test --only planes vt` for the direct scanout
regression. The pinned virtio guest must show the expected pixels, enter
direct scanout even with another placement in scrollback, and return to
GPU composition with a release fence. Check
`planes-*.png` alongside the KMS layout transitions in `bcon.log`.

Run `tests/automation/qemu/test --only kitty-keys bash zsh` to check
Shift+A and Shift+3 in raw Kitty keyboard reports and copy Japanese
command output using OSC 133 marks. The guest binds Ctrl+Shift+O for
the shell test only. The worker reads the pasted result after shell exit.

Run `tests/automation/qemu/test --only key-modes input` to hold A for 800 ms with DECARM off and on, check Enter with LNM enabled and disabled, check Backspace and Delete in both legacy modes, and verify that the next input starts with an empty line. Before sending keys, the guest verifies modifyOtherKeys, printer status, tab stop, palette and rendition replies. It cancels three requests before a valid one and checks the reply stream. The `dec-rectangle` frame checks every pixel in an 80×60 fill copied to a second rectangle and then erased from the original.

Run `tests/automation/qemu/test --only kitty-pad paste-bytes drag-history mouse`
to check Super+Ctrl+0 alongside the Ctrl+0 binding, keypad press/release reports, raw plain and bracketed
paste bytes, stationary edge scrolling, and ordinary horizontal selections.
The drag case checks every copied line, including those outside the viewport.

Run `cargo test --locked --release --bin bcon bench_gpu_timers -- --ignored --nocapture`
on a surfaceless GLES3 driver with `GL_EXT_disjoint_timer_query`. Set
`BCON_EXPECT_RENDERER` to a substring of the expected driver name to catch
software fallback. This test measures warmed full-pane redraws, scroll
copies, blits and RGBA image updates at 1080p and 4K. Each batch submits
eight operations before waiting. GPU intervals can include idle time.
The wall figure includes CPU work and completion, averaged per operation.
Neither figure includes KMS presentation. `BCON_BENCH_ONLY` filters text
cases only. Run without other GPU benchmarks and check GPU clock changes
before comparing results.

Set `BCON_TEST_DAMAGE_PNG=damage.png` when running the ignored `bench_gpu_text`
test to save the updated region in blue for each ASCII edit. The test compares
the full RGBA target with a fresh repaint before adding the tint.
The test replaces four textures of different sizes over eight frames,
verifies all replacement pixels and expects only four allocations.
It also checks clipped image quads and restores all five software pointer
shapes at the center and edges. The pointer timings include the background
copy and GL completion only. Run `tests/automation/qemu/test console-recovery cursor`
to check for trails across buffer swaps after hardware cursor failure.
The standalone `kitty` case checks alpha blending in reverse image ID order
and reveals the lower layer by deleting the higher one. It also reduces two
240×80 images to 60×20. A pattern with 25% white coverage must produce gray.
Opaque red and transparent blue alternate in pairs and as single columns.
Both halves must produce half-intensity red on black. Additional fixtures
check 4× reduction on each axis alone and 8× reduction on both axes using
different colors to detect stale frames.

Run `tests/automation/qemu/test --only row-damage` to compare eight
dense edits against a full repaint. This includes cursor jumps, Japanese text,
italic overhangs, combining marks and removing decorated text between two
unchanged rows.
The same terminal then switches to a sparse prompt for eight more edits.
The second comparison checks shrinking text, colored Japanese glyphs and
the adjacent rows after direct back buffer reuse.
Run `tests/automation/qemu/test rows` for the release timing benchmark,
or append paths to multiple bcon binaries in the desired order. Each
binary gets its own disposable guest. The worker reads 80 keys per case
and waits for the controller to capture the final display. The twelve cases
cover a line edit, a distant status update, one- and four-line scrolls,
edits below a Kitty preview, edits in its rows, one- and three-line edits below two
previews, deletion of both images, a full grid of alternating backgrounds,
and plain and styled sparse prompts.
Color probes check both previews and the cleared regions after deletion.
Inspect the first preview sample as well as the steady-state percentiles.

Use `tests/automation/qemu/test rows --mixed-styles work/before work/after`
for an ordinary edit, a line with Japanese bold and Latin italic, then
one-line scrolling. Each case sends 60 keys at 44 ms intervals. Compare
the first mixed edit separately to capture lazy face lookup and loading.

Use `tests/automation/qemu/test rows --prompts-4k work/before work/after`
for just the two prompt cases at 3840×2160, 40 keys each at 85 ms intervals.
The first case also prints the first total latency and the first and slowest
times from handling a key to writing to the PTY. Check these separately
from p95. In `bcon.log`, compare `IME focus active=true` with `IME round trip`.
An outstanding focus request can delay dispatch even if the key reply is fast.
Add `--virgl` for the virgl adapter. Check the reported KVM status and
renderer before comparing runs. CPU ms covers the terminal process over
each input sequence. RSS KiB samples that process after the last key.
Both exclude the PTY worker and host graphics stack.

Within one invocation, later runs must match the first run pixel for pixel.
The JSON rows under
`work/qemu/rows-*` report guest key-to-flip, render and swap durations
in milliseconds. The timing tracker can miss keys during warmup or
coalescing. The worker checks every input byte independently.

With `--vkms`, the KMS runner executes two release-mode Rust tests on
the disposable VKMS card. See `rust.log` for allocation, plane, fence,
VRR restoration, safe mode after a simulated flip timeout, invalid layout
and buffer lifetime checks. The
video-only comparison excludes common video upload. The text-only
comparison excludes common foreground rendering. Both exclude vblank.
The alternating-frame test measures preparation only. It compares forcing
an upload with reusing the retired buffer, flips between distinct images
and checks that a late alpha rejection invalidates partially written pixels.
The patch comparison writes one 64×40 region or two opposite 64×40 corners
of a retired image. Each case also times a full upload of the same changes.
All paths include DMA synchronization and dirty notification.
The live test waits for cursor installation because the initial modeset
discovers planes only after rendering its first GL frame.

After the probes release DRM, the runner bind-mounts the VKMS card over
card0 inside the guest and launches the normal bcon binary. Inspect
`state-0` through `state-15` for guest DRM debugfs snapshots. Only the
video framebuffer should change on frames 1, 5 and 8. Only the terminal
framebuffer should change on frames 2 and 7. Both should change on
frames 3 and 6. Frames 8–10 compare the combined subtitle planes with
the GL cursor fallback and verify removal. See `subtitle-*.png`.
Frames 11–15 compare every pixel after edits in opposite corners and the interior, a transparent
edit at the lower right that requires GL and a return to opaque scanout.
Inspect `patch-*.png` for the reconstructed image area.
The cursor test changes all five OSC 22 shapes twice. It checks the
256×256 VKMS cursor plane at the original position, compares artwork
between cycles and verifies that bcon allocates each shape once. The
terminal and video framebuffer IDs must remain unchanged. The atomic
probe masks the primary input fence property on one commit and checks
that rejected layouts also skip fence export.
Yazi then opens, leaves and revisits a 360×680 Sixel preview.
The runner checks that a trailing synchronized update keeps the image
on its plane and that Yazi can still process input and exit.

The optional VKMS module must match the guest kernel. The test guest
used Linux 6.12.121+deb13-amd64 with the Linux 6.12 VKMS sources built
against matching headers. The runner loads the supplied module only in
the disposable guest with overlay and writeback enabled. It expects
virtio on card0 and VKMS on card1. Each device must support 1024×768.
The VKMS run checks an unsupported layout, pending cross-device fences,
two planes and pixel readback. A separate producer fills a pair of PRIME
buffers with a changing pattern. The probe verifies every pixel for
direct scanout, video over a background, video under an ARGB strip,
removal and a software fallback after the driver rejects overlay scaling.
An offset source crop must match every expected pixel when accepted.
The standalone subtitle test changes a premultiplied translucent strip
and its background separately. On drivers exposing FB_DAMAGE_CLIPS,
`cell-full` and `cell-clip` alternate a 10×20 pixel change. The latter
includes creating and destroying the blob on each atomic commit.
The scaling fallback reverses both axes and halves the width. This is a standalone
KMS probe. Stock mpv sends Kitty data through the PTY or POSIX shared
memory. A successful VRR test commit alone
does not demonstrate a variable refresh display.

The logs in `work/qemu/kms-*/card*.log` contain submit and completion
times in microseconds. Compare `flip` with `atomic`, then `atomic` with
`fresh` (new framebuffer), `test` (extra test commit) and `fence`
(already signaled input fence and an output fence). The `copy` and
`prime` cases include a separate CPU producer. The `vt` application
case switches away and back three times and checks the original PID
and visible ready marker. The first two returns leave the terminal idle.
On the last return, `vt-hidden.png` must show the blue prompt written
while the VT was inactive, before the runner sends Enter.

## GPU rendering in a headless guest

The optional virgl path needs a C compiler, SDL2 and OpenGL development
headers, QEMU SDL and OpenGL modules matching the QEMU executable, Mesa
and virglrenderer. On Debian the additional packages include
`libsdl2-dev libgl-dev qemu-system-gui libvirglrenderer1` and, on versions
that package the modules separately, `qemu-system-modules-opengl`.
When using a local Debian amd64 QEMU with `QEMU_MODULE_DIR`, matching
packages can also be extracted with `dpkg-deb -x` into `work/qemu/gl`.
WSL2 needs `/dev/dxg`, Mesa D3D12 and the WSL libraries in `/usr/lib/wsl/lib`.

```sh
tests/automation/qemu/compare --term bcon --virgl --functional
tests/automation/qemu/compare --term bcon --virgl --only listing buffered bdir typing click play30
tests/automation/qemu/compare --term bcon --virgl --only shm30
```

Run all three with `tests/automation/qemu/check virgl`. This group is
opt-in because the host needs a supported GPU and matching modules.

Run `tests/automation/qemu/test --virgl --only planes kitty` to check the
vertical orientation of direct scanout, GL composition and transitions.
The capture hook follows the flip argument to QEMU's `egl_fb_blit` for
both the counter row and full frames. This requires an interposable blit
symbol for bottom-up sources, as in Debian's modular QEMU 11.1.3.
Without a blit callback the capture assumes a top-down source.

The guest runs bcon on virtio-vga-gl. Only the QEMU process uses the
offscreen SDL driver and the capture library compiled in its temporary
directory. QMP sends input. With no QMP software surface, the library
reads the fixed-size GL scanout on each swap. Functional cases publish
complete PPM frames. Numbered video cases record an RGBA scanline with
a host monotonic timestamp per swap and retain periodic full frames.
The scanline crosses the embedded counter and its bitwise complement.
A missing counter cannot be inferred from the player's drop statistics.
For virgl video, sample intervals in the report are swap intervals.
Check the host renderer in `qemu.log` and the guest renderer
in `result.json`. The runner rejects missing virgl and known software
fallbacks. GPU readback, file writes and polling add latency. Keep these
measurements separate from the default software comparison and native DRM.

### Checking 60 fps and audio

```sh
tests/automation/qemu/check motion
tests/automation/qemu/compare --term bcon --virgl --only hda60 --require-playback
tests/automation/qemu/compare --term bcon --virgl --only shm30 shm60 --require-playback
tests/automation/qemu/compare --term bcon --virgl --only shmhd60 shmfullhd60 --require-playback
tests/automation/qemu/compare --term bcon --virgl --only shm60 --mpv-shm-fix --require-playback
tests/automation/qemu/compare --term bcon --virgl --only shmhd60 shmfullhd60 --mpv-shm-fix
```

The optional `motion` group includes the direct and shared 60 fps cases.
It deliberately fails when the target is missed. `--require-playback`
requires every counter in order, no mpv decoder or output drops, no
Kitty decode errors, no gap over two frame periods and a measured
first-to-last duration within two periods of the source. Without this
flag, inspect `complete`, `seen`, `max_gap_ms`, player counters and
`kitty_errors` in the report. Use `--repeat` for independent strict runs.
Avoid concurrent VMs and compilation when measuring timing.

`hda60` uses stock mpv with 640×360 Kitty output and ALSA. Four 10 ms
pulses start on frames 0, 60, 120 and 180. The guest mixer is unmuted
only on its virtual HDA card. QEMU writes 48 kHz stereo to `audio.wav`
without sending sound to host speakers. Each channel must contain four
pulses spaced 1 s ± 10 ms apart. Their first samples must coincide across
channels. Every pulse needs a matching video frame within ±50 ms. This
test budget allows three frame periods for the virtual audio path.
`audio_minus_video_ms` compares observed WAV writes with display swaps.
Positive values mean later audio. QEMU file buffering, polling and
readback affect these estimates. They do not measure speaker latency.

`--mpv-shm-fix` tests a separate producer change. It fetches a pinned
mpv 0.40.0 source archive, applies [the Kitty patch](../../scripts/mpv-kitty-shm.patch)
and builds inside a disposable Debian guest with network access.
The resulting test player is cached under `work/qemu/mpv-kitty-*`.
The report records its SHA-256. The stock guest player, host packages
and default bcon security settings remain unchanged. Use the flag only
with shared-memory cases. Omit it to reproduce stock behavior. The
patched executable is for these isolated tests and is not installed.

## Comparing terminals in the background

See [performance measurements](../../docs/performance.md) for example results,
tradeoffs and the checks used to assess changes.

The comparison uses a separate GUI layer over the same application disk.
The launcher builds bcon in release mode. On first use it installs Debian's
Weston and Kitty, the WezTerm 20240203 stable AppImage and the community
Ghostty 1.4.0 Debian package from mkasberg/ghostty-ubuntu. Both GitHub
artifacts have pinned SHA-256 digests in `qemu/gui.py`. Prepare one image
at a time. Selecting foot or Alacritty creates a second cached layer
(`gui-foot-alacritty.qcow2`) over `gui.qcow2` with both Debian packages.
Selecting Tabby creates a separate `gui-tabby-1.0.238.qcow2` layer with
the SHA-256 checked Linux x64 package. The profile uses xterm.js Canvas
on Wayland with 10×20 cells. The memory sampler covers only the main
process, so omit Electron from total-memory comparisons. See the
[Tabby measurements and limitations](../../docs/tabby-terminal.ja.md).
If rebuilding the GUI base, rebuild its dependent layers too. Normal runs
use offline overlays with no host display or input.

```sh
# Optional Tabby comparisons and PTY responses
tests/automation/qemu/compare --term tabby bcon --functional --jobs 2
tests/automation/qemu/compare --term tabby bcon --bench
tests/automation/qemu/compare --term tabby bcon --only touchpad
python3 tests/automation/qemu/vt_audit.py --reference tabby

# Default comparisons, one VM at a time
tests/automation/qemu/compare

# Parallel functional run, up to four 4 GiB guests
tests/automation/qemu/compare --functional --jobs 4

# Timing only. For repeated measurements add --repeat 3.
tests/automation/qemu/compare --bench
tests/automation/qemu/compare --only touchpad

# Compare the scrolled frame with a full redraw and check Unicode widths
tests/automation/qemu/check scroll

# Guest startup stages in result.json and index.html
BCON_STARTUP_TIMING=1 tests/automation/qemu/compare --term bcon --only probe --repeat 3

# Visible listings and response under load, sequentially
tests/automation/qemu/compare --term bcon foot alacritty --only listing buffered bdir mixed typing click scroll
tests/automation/qemu/compare --term bcon foot alacritty rio --only listing mixed burst typing click --repeat 2 --reverse-even
BCON_FRAME_TIMING=1 BCON_STARTUP_TIMING=1 tests/automation/qemu/compare --term bcon --only scroll --cycles 3

# Time input during a 30 Hz Sixel preview and check for both colors
tests/automation/qemu/compare --term bcon --only preview

# Reuse one terminal and guest for a short memory and playback check
tests/automation/qemu/compare --term bcon --only mixed small60 --cycles 3
tests/automation/qemu/compare --term bcon --only idle --cycles 12
tests/automation/qemu/compare --term bcon kitty --only mixed cjkburst emojiburst --cycles 4

# Inspect mpv frame delivery and pacing on the virtual display
tests/automation/qemu/compare --playback
BCON_VIDEO_TIMING=1 tests/automation/qemu/compare --term bcon --only play60 small60
tests/automation/qemu/compare --term bcon --only hd60 fullhd60
tests/automation/qemu/compare --term bcon --only shmhd60 shmfullhd60
tests/automation/qemu/compare --term bcon --only av60
tests/automation/qemu/compare --term bcon kitty --only small60 --repeat 3
tests/automation/qemu/compare --term bcon --only kittyload play60 small60

# Compare direct and shared memory playback in the same guest
tests/automation/qemu/compare --term bcon --only play60 shm60

# Start bcon twice in one guest and time the second launch
tests/automation/qemu/compare --term bcon --warm --only flood

# Narrow a discrepancy to particular terminals and workloads
tests/automation/qemu/compare --term bcon ghostty --only geometry keys ime
```

Every terminal gets a fresh VM and the same virtio display (1024×768
by default, 2048×1152 for HD playback), QMP
keyboard and mouse, font file and application fixtures. bcon owns the DRM
seat directly. The five default references run on Weston with its DRM backend and
software GL. WezTerm uses the desktop shell and Alt+Enter after its first
frame. Kitty, Ghostty, foot and Alacritty use the kiosk shell. The desktop is outside the
terminal launch measurement. The terminal decides its cell metrics, glyph
fallbacks and scrollback policy. The test measures the grid from a colored
strip and calibrates character shapes for each terminal separately.

Request Rio explicitly with `--term rio`. The harness caches a separate
overlay with the checksum-pinned Rio 0.5.32 Debian package and Mesa Vulkan
drivers. Rio uses Lavapipe on Weston. The display-p3 setting preserves the
fixture marker RGB values in this guest. Check the measured grid before
comparing runs. Terminal PSS excludes the compositor process.

Open the printed directory's `index.html` to compare PNGs side by side.
Click a terminal name for its raw data. A difference is specific to this
configuration. A nonzero status indicates an interrupted run or a bcon
difference. Use `--strict` to fail on any reference difference as well.
Review entries require visual inspection. `--repeat` starts a new overlay
per round, so it tests repeatability and does not measure long-term leaks.

Compare two reviewed `--functional` runs with the same capture backend using
`python3 tests/automation/qemu/pixels.py BASELINE CANDIDATE`. Supply the
two printed comparison directories. The tool compares bcon's standard
100×37 grid, skips the ready screens ending in `-after` and fails on a
missing capture, changed resolution or unexpected RGB differences.
It reports masks for the LazyVim clock, lazygit commit hash and Zellij
session title separately. Review both btop captures manually since CPU
and process data change throughout the screen. Check the application
assertions even when the images match. Run the counter and comparison
tests with `python3 -m unittest discover -s tests/automation/qemu`.

- `probe` measures cursor replies after cursor motion, save/restore, margins
  and alternate screen use. Unicode sequence widths are reported separately.
  `ucs` compares the guest's wcwidth sample. A width match does not prove a
  font contains the glyph.
  With `BCON_FRAME_TIMING=1`, bcon also answers 100 serial PTY queries
  while the cursor is hidden. Each reply must match its expected format.
  `query_us` measures the complete exchange on the guest. `query_frames`
  includes a further 100 ms to catch delayed page flips and must be zero.
  A second pass sends 100 groups of controls that leave the display
  unchanged, each followed by a status request. The same timing and
  zero-frame checks apply to `state_us` and `state_frames`. The `xterm`
  pass checks 560 exchanges covering FbTerm colors, Linux palette reset,
  DEC display extent and device status,
  VTE termprops, conditional prompt newlines, cell metrics, rxvt color aliases,
  terminal parameters, scroll mode, key modifiers, printer and locator
  status, palette and rendition stacks, tab stops, cursor reports,
  rectangle attributes, cancelled queries and status strings. Three more
  passes cover empty synchronized updates (`sync`), Kitty transfers
  to an unplaced image ID (`transmit`) and deletes of a missing ID
  (`delete`). Each records the same `_us` and `_frames` fields. The
  transfer pass reuses a single 1×1 image across all 100 requests.
  The remaining passes check a failed put (`missing`), edits and copies
  to an inactive frame (`animation`) and status requests with 128
  virtual placements (`registry`). Two more passes clear an already empty
  line with EL and ECH (`erase`) and rewrite the same status followed by
  carriage return (`repeat`). Setup and cleanup are outside the measurement
  window. Two passes exercise cursor moves with the text cursor hidden
  (`hidden`) and a Kitty animation with one timed frame and a gapless
  root (`stationary`). Three image passes edit pixels outside a visible
  source rectangle (`crop`), blend transparent pixels and write matching
  pixels (`unchanged`), and put the same numbered overlay at its current
  position (`replace`). All fifteen frame counts must be zero.
  The `kitty` interaction case also reveals an edited pixel by changing
  the source rectangle and checks the resulting color.
  Run `BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe`.
- `style` checks an 80-step RGB ramp. Its screenshot also shows typography,
  emoji, Powerline and Braille. `geometry` checks continuous box strokes.
  `chafa`, `timg` and `sixel` explicitly request Sixel. `video` and `mpv`
  explicitly request Kitty graphics. A blank frame is specific to that path.
- `keys` compares key sequences and SGR mouse coordinates against one wheel
  report per notch. Terminals may scale wheel events. With
  `BCON_FRAME_TIMING=1`, the bcon worker also reads two keys with echo
  disabled and a hidden blinking cursor. Between them, three Shift+PageDown
  presses try to scroll past the live edge. The scroll attempts and the
  second key must leave `hidden_key_frames` at zero. `ime` checks the
  preedit, conversion and committed text from the same Ctrl+Space sequence.
  Compositor IME integration and terminal bindings both affect this result.
- `clipboard`, `tmux` and `nvim52` exercise OSC 52 and compare the actual paste.
- The editors split a document, search and save. Other apps reuse the guest
  commands from the bcon suite. The bcon-only suite adds detailed checks for
  OSC, IME inside editors, character-level layout and simulated touchpads.
- `--playback` runs mpv with `--vo=kitty`, no audio and no user configuration.
  A 640×360 YUV clip contains four seconds of numbered frames with a moving
  bar. Half a second at each end is excluded. `play30` and `play60` let mpv
  size the output to the terminal at 30 and 60 fps. `small60` requests 640×360
  at 60 fps for a common output size. Check the measured width in the report.
  The host decodes a counter and its complement from QMP screenshots. Green
  marks show unique frames observed. Counts are lower bounds. Gaps measure
  time between observed changes and include polling jitter. The JSON contains
  the timestamped counters and polling rate. A successful run requires visible
  frames and a clean mpv exit. Inspect the counts and gaps for regressions.
  This measures virtual display delivery, without codec or audio sync load.
  The mpv Lua probe records the maximum reported video output drops,
  decoder drops and delayed frames. These counters and the bcon log's
  Kitty decode count cover the entire five-second clip, including the
  unnumbered leader and trailer. At 60 fps compare them with 300 frames,
  while the display counter covers 240. A missing counter is unknown.
- `BCON_VIDEO_TIMING=1` adds CPU timings to the bcon guest. The gallery
  shows medians and p95 in microseconds for frames with an image upload.
  The JSON includes sample counts. Main-thread PTY reads, strict Base64
  decoding and streaming RGB expansion accumulate between submissions.
  AVX2 and NEON can decode straight into recycled RGBA storage.
  This work counts towards decode. Compare the per-frame sum of decode
  and convert when evaluating decoder changes.
  Upload measures GL calls including transfers before rendering. The
  `preupload` count tracks timed replacements during pending display flips.
  This time overlaps upload. Swap includes the buffer lock and
  submission. Flip ends at the DRM event. Driver work can move between calls
  and PTY reads can overlap a pending flip. Avoid summing the columns.
  Rerun without profiling for comparisons.
- `hd60` and `fullhd60` generate 1280×720 and 1920×1080 YUV input on a
  2048×1152 virtual display. A width mismatch fails the case. Run the
  shared-memory variants `shmhd60` and `shmfullhd60` on the same display size.
  Compare the QMP sampling interval with the 16.67 ms frame period before
  interpreting missing counters. Check mpv output drops as well.
- `av60` supplies five seconds of 48 kHz PCM to mpv's null audio output.
  The Lua probe samples the audio/video clock offset every 50 ms and
  records the largest absolute offset in milliseconds. Missing samples
  fail the check. Speaker and physical display delays remain unmeasured.
- `--only play60 opostoff60` compares the normal PTY with a trial that
  disables output post-processing on the guest PTY just for mpv. The
  worker restores the mode on exit. The normal tests and bcon itself
  leave the setting alone.
- `--only shm30` and `--only shm60` add `--vo-kitty-use-shm=yes` to terminal-sized
  playback at the corresponding frame rate with bcon's default settings.
  Compare `kitty_decodes` with the padded frame count. Inspect `kitty_errors`
  and its subset `shm_open_errors` for disappearing shared-memory names.
  mpv can report zero drops even when bcon cannot open every frame.
- `--cycles N` repeats selected timing cases in the same live terminal.
  The gallery and `result.json` show the last cycle. For key, typing,
  click, Sixel preview and Kitty transfer latency, `pooled_latency` and
  the gallery's “all cycles” rows also summarize all raw events across
  completed runs. Each case needs 100 samples in every requested cycle.
  The pooled p95 and p99 use nearest ranks across the combined samples.
  The gallery compares first and last memory samples for each workload.
  Each completed cycle
  appends all measurements, cumulative elapsed time and terminal RSS to
  `cycles.jsonl`. Each record also includes `memory_kib` for each completed
  workload. The guest reads the terminal process's `smaps_rollup` and
  groups mappings from `smaps` by pathname. The HTML and
  `initial_memory_kib` report RSS, PSS and private clean plus dirty pages
  for each group. Driver allocations can also land in the heap or anonymous
  mappings, so these groups do not measure ownership by subsystem.
  Per-mapping PSS rounding and sampling times can affect the sums. `Heap_Size` is the mapped size,
  `Heap_Rss` counts resident pages and `Heap_AnonHugePages` tracks anonymous
  huge pages within that mapping. These overlap and exclude separate
  allocator mappings. Repeat `idle` to check whether huge page promotion
  raises RSS with a constant heap size even without application traffic. Compare
  anonymous, file-backed and shared memory PSS separately. These figures
  exclude other processes such as Weston and mpv.
  The run stops on a difference. Start with a short run,
  then increase the count to cover the desired duration. Compare the same
  point in each cycle after caches and scrollback fill. For cold launches
  use `--repeat` instead.
- `--only kittyload` measures 100 key-to-marker times while writing
  pre-encoded 640×360 red and blue RGB images at up to 60 Hz using direct
  Kitty transfers. It verifies both colors on the virtual display and
  records how many images the guest sends per second. The guest checks
  input between full images, so a key can wait for a pending write.
  Use `small60` and `play60` to measure distinct frames with mpv.
- `--only preview` alternates opaque red and blue 640×360 Sixel frames at
  up to 30 Hz. It samples a separate marker after each of 100 keys and
  requires both image colors to appear. The rate counts frames sent. It
  does not measure how many frames became visible.
- `mixed` records five 10,000-line bursts per workload using ANSI colors,
  Japanese, then emoji including flags and ZWJ sequences. Each burst ends
  with a cursor position reply. Compare like workloads across binaries.
  The final RSS includes scrollback, driver pages and font caches.
- `tests/automation/perf-text` requires Linux perf with user-mode cycle
  counters. It verifies cached shaping against fresh plans, then runs
  five measurements and a sampled profile each for shaping and scrolling.
  It uses `BCON_FONT`, falling back to the QEMU font when available.
  The printed directory under `work/` contains the test executable,
  logs, counters, perf data and reports. Compare runs with the same font
  on an idle host. See the [profiling results](../../docs/performance.md#profiling-the-text-and-presentation-paths).
- `cargo test --locked --release --bin bcon bench_shaped_rows -- --ignored --nocapture`
  times 100-column rows with 32, 300 and 600 distinct strings. It checks
  wide glyph fallback, empty continuation slots and results across cache
  generations. Set `BCON_FONT=work/qemu/mono.ttf` for the QEMU font.
- `cargo test --locked --release --bin bcon bench_pty_spawn -- --ignored --nocapture`
  runs 10 warmups and 100 measured launches. The three cumulative times
  cover opening a PTY, starting `/bin/sh -c` with a controlling terminal
  and reading its first marker. No prompt, GPU or user profile is involved.
  The comparison report records the release executable size as `binary_bytes`.
- `--only listing syncls buffered bdir` compares GNU ls, the same ls
  with synchronized updates, ls with 64 KiB stdout buffering, and the
  repository's wrapper combining buffering and synchronization. All
  use `-1 --color=never` on 10,000 real files in the C locale. Fixture
  creation is outside the timed region. Each of 11 QMP keys starts one
  process. The host compares the visible filename numbers to the final screen,
  checks every displayed row number including the prompt marker, then
  verifies earlier numbers with the mouse wheel on the last run.
  `*_ms` is the median time to the first observed final row pattern.
  `*_partial` counts runs with an observed intermediate row pattern.
  Unsampled frames may exist. `*_process_ms` records elapsed guest command
  times, including spawn, output backpressure and exit. The report shows
  `*_process_median_ms` separately. The host and guest intervals overlap.
  Subtracting their medians cannot isolate rendering costs.
  Each entry in `*_child_usage` corresponds to the same index in
  `*_process_ms`. The worker samples Linux `RUSAGE_CHILDREN` around each
  invocation and records user and system CPU milliseconds and voluntary
  and involuntary context switch counts. These cover reaped children.
  A voluntary switch alone cannot identify a blocked PTY write. No
  other child runs in this interval. The HTML table shows medians.
  Set `BCON_LISTING_TIMING=1` with `--only listing` to estimate how
  much time precedes and follows each command. The host bounds the
  guest clock offset with 40 SSH round trips before and after the series.
  The report includes the half range of those bounds. Inspect
  `listing_phases` in result.json for paired intervals. The final interval
  includes worker output, presentation and screen sampling. A negative
  estimate can occur if final rows precede exit or clocks drift.
  `syncls` wraps the command with DEC mode 2026. Terminals that support
  it can defer intermediate frames while continuing to parse the output.
  Inspect the partial count. The same fixture also times 11 runs with
  stdout on a separate PTY using the same tty settings. A Python loop
  reads through EOF and verifies 10,000 lines outside the timer. The
  `drain_ms` median includes process launch, PTY traffic and reader
  overhead. It is a control, not a lower bound or a terminal ranking.
  For the four listing and three burst cases, `*_counters` gives
  differences across all 11 samples. Linux `/proc/PID/io` reports read-like
  calls (`syscr`) for the whole terminal process, including unrelated file
  descriptors. `/proc/PID/status` reports voluntary and involuntary context
  switches for the main thread. Sampling occurs outside the key timers.
  The counts include the test handshakes and, for listings, the wheel check.
  `typing` and `click` separately measure input during continuous output.
- The scroll case checks for a second framebuffer when it fits within
  8 MiB. After timing ends, the guest clears the screen and writes the
  visible rows again without scrolling. The host compares `scroll.png`
  and `scroll-redraw.png` pixel for pixel. The surfaceless GPU benchmark also
  compares the final RGBA pixels after 120 frames with 1, 8 and 30 rows
  per step. The 30-row case deliberately exceeds the live cutoff.
- `BCON_LATENCY=1 tests/automation/qemu/compare --term bcon --only kittyload preview --cycles 3`
  records `kittyload_key_stages` and `preview_key_stages` for each cycle.
  Compare each stage by index with the matching host `*_latency_ms`
  list. `pty_bytes` counts bytes parsed for the focused pane after
  key transmission through the batch that first changes its output.
  The guest tracks the first visible output change after key
  dispatch, which can be an image update. Only the host checks the
  response marker. A missing guest total invalidates alignment for the
  entire cycle of that case. Stages with missing samples are omitted.
  The idle frame-count check does not apply to continuous image updates.
- `BCON_LATENCY=1 tests/automation/qemu/compare --term bcon --only latency`
  records bcon's key stages in `key_stages` and shows medians in the HTML
  report. Queue runs from the libinput timestamp to key handling. Send
  includes IME dispatch and acceptance into the PTY input queue.
  The separate `ime_ms` samples time fcitx5 ProcessKeyEvent calls for
  presses. They overlap send and can include keys without a visible echo.
  The first Return used during grid calibration is reported separately
  as `first_ime_ms`. Use `--only ime latency` on fresh boots. With
  key timing enabled, the IME case requires a calibration reply and
  the latency case checks for 100 fcitx5 calls after that reply.
  `preload_mozc` records whether bcon requested early loading by
  calibration time. Inspect the preedit and conversion screenshots.
  `key_stages.total_ms` measures guest input through page flip. With
  `BCON_FRAME_TIMING=1` as well, the profile check counts guest frames
  during the 100 color changes. It accepts 100–149 to allow incidental
  redraws and catch a redundant swap on most keys. The count excludes
  the Return that ends the test. Keep diagnostics off for normal timing runs.
- `BCON_FRAME_TIMING=1` logs frame retirements on the guest monotonic
  clock. Each `BCON_DRM_FLIP` line records the raw sequence number, KMS
  timestamp and guest monotonic dispatch time in microseconds. The scroll
  result includes these as `scroll_drm_flips`. A sequence can remain zero
  on virtual hardware. Check clock domains before subtracting timestamps.
  For a fixed output, `scroll_flip_p95_ms` measures the nearest-rank 95th
  percentile of consecutive KMS timestamp gaps. `scroll_scanout_hz` divides
  refresh counts by elapsed KMS time over at least 500 ms. It is omitted
  for stationary or reset counters. Neither metric measures key latency.
  Do not combine traces from different CRTCs or modes.
  Compare `scroll_retired_us` relative to the worker start with
  `updates` and host `scroll_poll_ms`. These clocks have different origins.
- `BCON_STARTUP_TIMING=1` records cumulative `startup_us` in the guest
  from bcon main entry. The PTY mark records terminal creation. Device,
  input and fallback font setup overlap. The retired mark records the end
  of the first content submission or its pending flip, including synchronous
  fallback. It does not guarantee that the worker marker was present or
  visible on the host. Compare uninstrumented runs for overall latency.
- For sequential runs with complete positive timing values, the HTML report
  shows `100 × (bcon time / fastest peer time − 1)` per timing row. Negative
  values indicate a shorter elapsed time. Check the operation results and
  display geometry before interpreting these differences.
- `--bench` runs sequentially. `startup_ms` uses the guest clock from just
  before launching the terminal to the Python PTY worker starting.
  `visible_ms` uses the host clock from signaling the guest over SSH to
  detecting the first green worker marker anywhere on the QMP display.
  It includes signaling, the guest timestamp helper and frame polling.
  The PTY can start while the graphics driver is loading. Use the marker
  time for first visible output and compare under the same host load.
  WezTerm goes fullscreen after this measurement. `--warm` first starts
  bcon with the same worker, waits for it to exit and reuses that guest.
  Default runs start with a fresh guest, with host caches uncontrolled.
  RSS and three seconds of idle CPU cover the terminal process only.
  CPU is relative to one core. `latency` times 100 QMP keystrokes through
  detection of a changed color strip, including virtual input, application
  echo, composition and screenshot polling. p95 and p99 use nearest ranks.
  Each sample starts 70 ms after the previous observation. Refresh phase
  and polling cadence can affect these numbers. Compare runs under the
  same settings and use the raw samples in `result.json` to inspect outliers.
- `typing` and `click` repeat the color test while a scrolling region
  below the marker receives bursts of 32 lines at up to 120 Hz. Inspect
  the achieved rows per second alongside each timing. The mouse test
  measures left button press to visible response. It requires a matching
  SGR release before the next press. Both tests record 100 samples.
  Each entry in `click_capture_counts` counts screen reads up to and
  including the first matching image for the corresponding entry in
  `click_latency_ms`. These reads can sample the same guest frame.
- `--only touchpad` measures the time from the first two-finger motion
  submitted through guest uinput to the first complete SGR wheel report
  read by the foreground application. Both timestamps use the same guest
  monotonic clock. It includes gesture recognition and the distance
  needed to produce a wheel step. It excludes display response and
  physical device latency. Run separately from `--bench` with one job.
  The fixture alternates directions for 20 gestures at each speed,
  moving 0.4 or 1.2 mm per sample with a 12 ms pause. Each gesture has
  17 movements and a lift. The JSON records the first delay, report
  count and wrong-direction count per gesture. Missing or reversed
  gestures fail the check. Scroll multipliers and thresholds vary, so
  compare the number of reports as well as the median and p95.
- `scroll` counts distinct frame markers captured during 120 updates paced
  at 60 Hz, four new lines per update. This is a lower bound on observed
  updates. `flood` reports the median of three 10,000-line bursts of 70 ASCII
  columns. Each burst ends at a cursor-position reply. This includes PTY
  writes, parsing, scrollback and any intervening draws, but does not wait
  for final scanout. Compare `rss_kib` with `rss_after_flood_kib` to observe
  the process memory after the three bursts. History limits vary by terminal.
  To isolate parsing and history on the host, run
  `cargo test --release --bin bcon bench_terminal_scroll -- --ignored --nocapture`.
  To measure Sixel decoding with and without raster dimensions, run
  `cargo test --locked --release --bin bcon bench_sixel_decode -- --ignored --nocapture`.
  The test compares every decoded pixel against the reference image.

- `burst` sends a key that triggers the same 10,000 lines followed by a
  colored marker. The median of 11 key-to-marker times includes the final
  virtual display update and QMP polling. There is no cursor query.
  Check the final capture for all 70 digits of each interior row. A failed
  output check suppresses the time advantage label for that workload.
- Run `tests/automation/qemu/compare --term bcon foot --only regionburst`
  separately to time the same ASCII burst inside a scrolling region
  starting on row two. The final capture must retain the header on
  row one and all 70 digits on each interior row. This exercises
  scrolling that does not add lines to the main history.
- `cjkburst` and `emojiburst` use the Japanese and emoji lines from `mixed`
  with the same 11 key-to-marker samples. After timing, the last capture
  is checked across all interior rows. Japanese rows must show the calibrated
  Japanese glyphs and the expected Rust column. Emoji rows must have color in
  each of four icon positions and the expected following text position.
  This detects missing rows, color loss and width drift. Inspect the PNGs
  to verify individual glyph shapes.

These tests compare entire virtual display paths. Use physical hardware to
measure input-to-photon latency, GPU efficiency, high refresh rates and tearing.

### Alternating startup samples

Save each `cargo build --locked --release` binary outside `target` before
switching revisions. Use the same toolchain and dependencies. With the
comparison guest prepared and a host C compiler targeting its architecture,
run from the repository root, sourcing `work/qemu/env` first if using a
local QEMU installation.

```sh
python3 tests/automation/qemu/startup.py work/before work/after --cache warm
BCON_STARTUP_TIMING=1 python3 tests/automation/qemu/startup.py work/before work/after --cache cold
BCON_STARTUP_TIMING=1 python3 tests/automation/qemu/startup.py work/before work/after --cache shader --virgl
```

Run each cache condition separately on both backends. One invocation
requires KVM and reuses one guest. Round zero primes both builds and
saves the worker frames. Exclude it from statistics. The next ten pairs
(change with `--repeat`) alternate AB and BA. Read `summary.json` for inclusive quartiles, median reduction and
paired wins. The top level covers the first visible marker. The `rss`
section compares resident memory in KiB. See `samples.jsonl`,
`builds.json`, per-launch logs and `qemu.log` in the printed directory.
The worker draws the green strip and text used by `compare`. The launcher
and signaling differ, so compare times within a harness.

- `warm` reuses guest pages and the Mesa cache directory.
- `shader` retains pages and uses a new guest Mesa cache directory each time.
- `cold` additionally syncs and drops clean page, inode and dentry caches
  in the disposable guest immediately before each measured launch.
  Guest services stay running. No condition clears host or GPU caches.

The C launcher samples the monotonic clock just before writing the stamp,
closing the file and calling exec. `exec_to_main_us` includes these operations,
kernel loading and Rust runtime setup. The first main timestamp follows the
timing environment check. `startup_us` is cumulative from main. Subtract
start from end within each worker. `gpu_ready` precedes binding on the
display thread. Shader suffixes `vs`, `fs` and `link` include status checks.
`pty_change` means the terminal processed a visible change. `flip_event`
records DRM event handling and can be absent for synchronous presentation.
Only `visible_ms` checks for the marker on the host. RSS, faults and CPU
ticks sample the launcher and terminal process about 150 ms later, excluding
the PTY child. Recheck without instrumentation before drawing conclusions.

The top-level `before` and `after` summaries count host samples strictly
below 100 ms in `under_100_ms`. With tracing, `exec_to_pty_frame_us` adds
the guest launcher interval to first-frame retirement only if a visible
PTY change was processed by `frame_start`. The summary reports eligible
`pty_frame_counts` and includes a separate `exec_to_pty_frame` comparison
in ms only when every measured launch qualifies. This checks guest timing
without counting a blank first frame as startup success. A PTY change
alone cannot identify the marker or establish physical scanout time.

For a deferred first modeset, split the guest `startup_us` trace at
these boundaries. Compute differences within each launch.

| Interval | Work |
| --- | --- |
| `initial_commit_start` → `modeset_test_start` | Build atomic request and clone for validation |
| `modeset_test_start` → `modeset_commit_start` | TEST_ONLY |
| `modeset_commit_start` → `modeset_commit_return` | Blocking commit including any wait for the rendering fence |
| `modeset_commit_return` → `modeset` | Finish switch, drain events and discover planes |
| `initial_cursor_start` → `initial_cursor_created` | Attempt hardware cursor creation and installation |
| `initial_cursor_created` → `initial_cursor_done` | Position the cursor or request software redraw |

Legacy KMS lacks the atomic markers. Check the log for retries and
fallbacks because each marker records its first occurrence. The host
can observe output while cursor setup is still running.

For first input checks add `--echo-delay-ms 0` or `--echo-delay-ms 50`.
The worker sets raw input before displaying the marker. The host sends
x after the specified delay and waits for the worker to draw a second
color strip with x. Read `echo_ms` (key injection to visible echo) and
`launch_to_echo_ms` (from the same start as `visible_ms`, including the
delay) in `samples.jsonl`. The `echo` and `launch_to_echo` sections in
`summary.json` compare these times across complete pairs.
In these runs CPU and memory sampling follows echo detection.

For a diagnostic run add `--virtio-tablet` to replace QEMU's USB tablet
with a virtio tablet. Keep the default USB tablet for comparisons with
earlier reports. Each guest records `input-devices.txt`. Match
`Handlers=... eventN` against `eventN_start` and `eventN_open` in
`startup_us`. Their difference measures the first open attempt of the
node, including any libseat request. It also records failed opens.
With tracing enabled, `summary.json` pairs the event numbers under
`device_open` with their device names from that boot. It also summarizes
`seat_assignment`, `font_lookup` and `keymap`. Each interval is included
only when both endpoints are present in every measured launch of both
builds. Compare names across guests because event numbers can change.
`libinput_start` to `libinput_assign` measures context setup.
`libinput_assign` to `libinput` includes enumeration and device opens.
The font lookup worker compiles the keymap from `xkb_start` to
`xkb_ready` before `fonts_start`. Measure the remaining wait and
keyboard setup from `libinput` to `input`. Older builds start keymap
compilation after `libinput` and lack `xkb_ready`.

If the GPU worker can prepare renderers during input setup,
`surfaceless_start` precedes the temporary binding, `worker_gles_symbols`
marks the first GLES loader and `renderers_ready` precedes `gpu_ready`.
Otherwise the same renderers initialize after the atlas. `shaders` still
marks the point where the main thread has configured all renderers.
An active unprivileged launch can set the mode with the first composed
buffer. In that case `modeset_deferred` replaces the neutral frame,
`initial_commit_start` follows `lock`, and `modeset` marks the return
from the blocking switch. The interval up to `submitted` also includes
cursor setup. No separate first flip event is expected. The runner
checks this order in traced comparisons. Safe mode and privileged login
retain the neutral swap before rendering. In either case inspect
`pty_change` and the actual screen for useful output.

Check logs for retries before interpreting traces. Only the first mark
for each name is retained.

## Reserved Linux sessions

For a reserved physical or Parallels session, connect over SSH and start Codex there.
Codex runs the controller locally through that SSH session. The tested apps
run inside bcon on a real foreground VT on the same machine. Screenshots and
results are local files that Codex can inspect. No macOS automation or Parallels
API is required for the initial workflow.

The intended loop is: inspect state, launch a fixture scenario in bcon, send
keys, capture the rendered frame, inspect it, and record a verdict with evidence.
This workflow still requires manual coordination. SSH PTY output alone is not visual evidence
about bcon. Headless machines without a usable DRM display need separate setup.

Initial setup may require the user to prepare a reserved bcon session and grant
the input helper appropriate access. Routine runs should then need no manual
key presses or visual judgments from the user. The controller must stop if the
test session is no longer reserved or the expected application has exited.

## Inventory

Run from the agent's shell or over SSH, outside the tested terminal:

```sh
python3 tests/automation/probe.py --tty tty2 > /tmp/bcon-test-environment.json
```

Python 3 standard library only. This is read-only: no sudo, key injection,
package installation, service restart, or VT switch. Missing tools and access
denials are reported. It does not certify that the environment is ready.

## Temporary input helper

Requires Linux with pidfd support (kernel 5.3+), Python 3.9+, libevdev.so.2
(Ubuntu/Debian package `libevdev2`), and /dev/uinput. No build step is needed.
Reserve the foreground bcon session exclusively and log in as the test user.
Do not type concurrently or use this against a root shell.

In a separate SSH session, from the repository root:

```sh
sudo /usr/bin/python3 -I -B tests/automation/input_helper.py serve --user hiro --tty tty2
```

For a command usable from any directory, install the shell launcher once as
your regular user (from the repository root):

```sh
mkdir -p ~/.local/bin
ln -s "$(pwd)/tests/automation/bcon-test-input" ~/.local/bin/bcon-test-input
```

Ensure `~/.local/bin` is on PATH. The launcher resolves its symlink to locate
the Python helper, so keep this checkout available. On the current development
machine it is already installed for `hiro` and that directory is on PATH.

```sh
bcon-test-input                    # sudo prompt, current user, tty2
bcon-test-input start --tty tty3   # choose another VT
```

Client commands need no sudo: `bcon-test-input status`,
`bcon-test-input screenshot`, and `bcon-test-input tap CTRL+SHIFT+ENTER`.
Stop the foreground helper with Ctrl+C. `bcon-test-input --help` lists usage.

Replace `hiro` with the actual test account. `-I` isolates Python's import path
and environment. The helper looks up the MainPID of `bcon@tty2.service`; for a
manually launched bcon use `--pid PID`. The process must have tty2 as its
controlling terminal and tty2 must be foreground. It does not switch VTs,
log in, restart services, or reload systemd units.

The helper opens uinput, pins the target process with a pidfd, clears supplementary
groups, and drops to the specified user's UID/GID before creating the virtual
keyboard and listening. Wait for the JSON `"ready": true` message. It waits two
seconds for device hotplug; this does not guarantee bcon received the device.

In the Codex SSH session, as that same user:

```sh
python3 -I -B tests/automation/input_helper.py status
python3 -I -B tests/automation/input_helper.py screenshot
```

`screenshot` taps PrintScreen. Its successful response confirms event submission,
not PNG creation or display correctness. Check the configured screenshot binding
and directory, then inspect the new image separately. Do not assume a default
key binding if bcon's configuration was customized.

After establishing the expected screen, examples of deliberate test operations:

```sh
# Default split-right binding (confirm the actual configuration first).
python3 -I -B tests/automation/input_helper.py tap CTRL+SHIFT+ENTER
# Type without submitting; text requires US layout, CapsLock off and IME off.
python3 -I -B tests/automation/input_helper.py text 'echo bcon-test'
python3 -I -B tests/automation/input_helper.py tap ENTER
```

Text accepts up to 256 printable ASCII characters; it does not append Enter.
Key names include A-Z, 0-9, F1-F12, arrows, HOME, END, PAGEUP, PAGEDOWN,
BACKSPACE, DELETE, TAB, ENTER, ESC, PRINTSCREEN, and keypad keys. Modifiers
are CTRL, SHIFT, ALT, and SUPER. Each request is a complete tap, with modifiers
released in reverse order; persistent key-down requests are not supported.

The socket defaults to `/tmp/bcon-input-UID.sock`, mode 0600. Both ends verify
peer UID using SO_PEERCRED. An alternate path may be set with `--socket PATH`
**before** the subcommand, on both server and client. Existing paths are never
overwritten. If SIGKILL leaves a stale socket, first confirm no helper remains,
then remove only that socket as its owner before restarting.

The helper latches a disabled state if it observes a VT change or target-process
exit. Start a new helper to rearm. Requests are bounded; disconnects cancel
remaining taps, and I/O errors terminate the helper and destroy its device.
Ctrl+C, SIGTERM, or SSH hangup also clean up. A failed/aborted request may have
partially typed text: inspect the screen rather than retrying automatically.
VT-switch, Ctrl+Alt+Delete, and Alt+PrintScreen chords are rejected.

Input is seat-wide, not directed to a particular process. Foreground checks
reduce accidental input but cannot make key delivery atomic with VT changes or
concurrent physical keyboard activity. Do not use other sessions on the same
seat during a test. The helper cannot detect whether an app has exited to a shell;
that belongs to the scenario controller. Ctrl+C in the helper SSH session is the
manual stop mechanism.

To run protocol/lifecycle tests without root or real key injection:

```sh
python3 -B -m unittest discover -s tests/automation -p 'test_*.py' -v
```

These tests use a fake keyboard and real Unix sockets. They do not validate
privilege dropping, libinput hotplug, actual key delivery, or PNG capture.

## Proposed runner

1. Reserve a test VM/session and fixture directory. Fix display dimensions,
   font, locale, keyboard layout, and bcon configuration. Record actual bcon
   and application versions, not just executable paths.
2. Run a user-owned test worker inside bcon. It launches only the chosen scenario
   with a timeout, isolated application configuration, and disposable files.
   Login remains an explicit setup step; do not type passwords automatically.
3. From the controlling shell, send a bounded sequence of virtual-keyboard
   events through uinput. The repository's keypad check is an existing example.
   Verify the expected foreground VT and bcon process before input, release all
   held keys on cancellation, and stop on unexpected state. VT checks cannot
   eliminate races with concurrent human input: reserve the session exclusively.
4. Trigger bcon's screenshot key and wait for a new, complete PNG. Copy it to a
   unique scenario artifact immediately. Existing screenshot names have only
   second precision; serialize captures to avoid collisions. Confirm configured
   screenshot key/path rather than assuming defaults.
5. Check expected application behavior, inspect images, and record evidence.
   Save before/after service counters and relevant logs; report timeouts, missing
   dependencies, and uncertain visual results separately from passes.
6. End the scenario, verify terminal restoration, and remove the virtual input
   device. Do not automatically restart the user's normal bcon service.

The input helper uses the temporary sudo startup above; do not make /dev/uinput
world-writable or run test applications as root. A dedicated VM is preferable;
a reserved test window in the existing VM is an alternative.

## Visual verdicts

### Composed-frame screenshot regression

On a reserved bcon session running the revised binary:

1. Capture a single-pane shell. Check visible terminal text and the terminal
   cursor (take multiple captures if it is blinking).
2. Open a second tab, split it horizontally, and type different labels in each
   pane. Capture after input settles. Expect both labels, the pane divider and
   the bottom tab bar with the active tab indicated.
3. Move focus, zoom, then unzoom. Capture each settled state and check the cursor
   and tab indicator against the active pane/tab. Treat changed text visibility
   on resize as a separate finding, not automatically a screenshot bug.
4. Capture a visible notification/progress overlay when a fixture is available.
   Expect the overlay in the PNG. Wait for the previous screenshot success flash
   to expire between captures; a screenshot must not contain its own success flash.
5. Close only the test tab and confirm return to the original session. Compare
   service PID/restart counters before and after.

Before the fix, capture ran against the content FBO before screen composition:
tab bars, terminal cursors and later overlays were absent. Capture now belongs
after composition and before buffer swap, within the presentation guard. Requests
remain pending while presentation is deferred by synchronized updates or VT state.
The hardware mouse cursor is a separate DRM plane and is not captured. A PNG
still cannot prove successful scanout, absence of flicker, or VT recovery.

Actual post-fix display verification requires deploying the revised binary;
unit tests and a successful build alone do not establish this regression pass.

- Start with explicit assertions: text present, selection moves, borders align,
  CJK/emoji do not overlap, scrolling clears old content, and exit restores the
  terminal. Store the action sequence and expected result with each image.
- Agent image review can find visible defects but can also miss them. Preserve
  images and reasons; use `needs-review` for ambiguous results.
- Establish reviewed baselines before using image differences. Mask dynamic
  regions such as clocks/cursors; a matching baseline alone does not prove
  correctness, and different terminals need not render identical pixels.
- With the screenshot timing fix, bcon screenshots sample the composed default
  framebuffer before buffer swap. They do not independently prove successful
  display scanout or absence of flicker. Host-side VM captures or
  video are a later complementary check, especially for VT recovery.
- Publish results as "tested version/scenario/environment", not blanket support
  for every feature of an application or every GPU.

## First scenarios

Begin with one deterministic input/capture round trip. Then add fzf selection
with a fixed list, Neovim editing/search of a disposable Unicode fixture, and
yazi navigation/preview of a fixture directory. Add btop and lazygit after this
works; their dynamic content needs tailored assertions. These are candidates,
not compatibility claims. Do not install/update applications implicitly.

## Inspection on 2026-09-26

- Parallels, Linux aarch64; bcon@tty2 active with tty2 foreground.
- /dev/uinput exists but is not writable by the agent user.
- bcon has PNG screenshots and existing uinput tests; no new product control API
  is needed for the initial prototype.
- systemd reports NeedDaemonReload=yes. Confirm the intended unit/binary before
  a run; do not silently reload/restart the active session.
- NRestarts=2 at inspection is only a baseline, not evidence of a new crash.
- Found nvim, vim, yazi, btop, fzf, lazygit, and tmux executable paths; their
  versions and compatibility have not been verified by this inventory.

## Live verification on 2026-09-26

The composed-frame fix was deployed and tested through the input helper at
1024x936, rotation 0 on the Parallels VM. Captures contain the terminal cursor,
tab bar, divider and an OSC 9;4 progress overlay (42%). Focus changes, zoom/unzoom
and test-tab cleanup were exercised. Service PID stayed 20247 with zero restarts.
PNG pixel checks confirmed the tab background and divider in both focus states.
Local evidence: ~/.local/state/bcon-test/screenshots/composed-frame-regression.md.
Hardware cursor planes, rotation, sync-update deferral and VT recovery are not
covered by this check. Text visibility changes on resize remain a separate
review candidate; this change does not claim to fix reflow.

## Keyboard forwarding checks

`keylog.py` runs inside bcon and logs the raw bytes it receives, optionally
on the alternate screen (`--alt`), with the Kitty keyboard protocol
(`--kitty`) or with SGR mouse reporting (`--mouse`). `keyboard_checks.py`
types the keylog command into the shell through the input helper, sends
keys, and compares the bytes. Run it over SSH, not inside the tested bcon.
Start with an idle shell prompt focused on the
reserved VT and the helper running:

```sh
python3 tests/automation/keyboard_checks.py            # selection, Shift+nav, Kitty
python3 tests/automation/keyboard_checks.py --locks    # CapsLock across sudo chvt; restart the helper when asked
# with [keyboard] xkb_options = "ctrl:swap_lalt_lctl", restart bcon and helper:
python3 tests/automation/keyboard_checks.py --swap
```

`--locks` has not been run since it gained the helper-restart pause.

### From the Parallels host

`prl_checks.py` runs the same kind of cases from macOS without SSH or the
helper. It types through `prlctl send-key-event` (the VM's virtual keyboard,
so held keys and repeats are real), and keylog writes into this checkout's
`work/prl/` (gitignored), which the guest sees through the shared folder.
Screens are saved with `prlctl capture` to `work/prl/shots/`. The guest must
mount this checkout (default `~/prj/bcon`) and bcon must show an idle shell
prompt:

```sh
tests/automation/prl_checks.py --copy CTRL+SHIFT+W --paste CTRL+SHIFT+Y  # keybinds from the guest config
tests/automation/prl_checks.py --swap        # with xkb_options = "ctrl:swap_lalt_lctl"
tests/automation/prl_checks.py --list        # case names for --only
```

Parallels drops injected key presses and releases now and then, more so
under load. A lost release makes bcon repeat the key. The runner sends every
release twice, retypes a mistyped launcher, retries a failed case once
(printed as RETRY) and releases all keys if the screen keeps changing.
CapsLock is not tested this way: Parallels resyncs it with the Mac and the
two drift apart; `locks-vt` uses NumLock instead.

`prl-key` sends single keys the same way, e.g. to fix a stuck lock:

```sh
tests/automation/prl-key CAPSLOCK      # also chords (CTRL+ALT+F2) or scan codes (58)
```

If bcon's CapsLock still disagrees with the Mac, restart bcon.

Mouse input, held keys and IME toggles are not covered by the helper and
need a manual check.


## Replaying recorded programs

```sh
tests/automation/replay.py record
tests/automation/replay.py compare OLD NEW bench_history_rows bench_sixel_decode
```

`record` runs the installed editors, pagers and monitors in a 160×48 PTY with an
empty home directory and stores their output in `work/replay/rec`. `compare`
builds two committed revisions with the release profile, appends the same test
to both and alternates them on one CPU. The test feeds each recording to the
terminal in 4 KiB reads and expands changed rows as the renderer does, except
for plain ASCII rows. It excludes PTYs, shaping and the GPU. Further arguments
name ignored timing tests that exist in both revisions. Speedups above 1 favor
NEW. Compare the best and median columns and repeat the run on an idle host.
Passing the same revision twice shows the noise of the host.
`work/replay/last.log` keeps the raw output. Recordings contain local file
names, so do not commit them.

## Offscreen GPU timing

Run from the repository root on Linux with Mesa and a monospace font.

```sh
tests/automation/gpu-bench llvmpipe
# Linux guest with access to a virgl render node
BCON_EXPECT_RENDERER=virgl tests/automation/gpu-bench auto
# WSL with D3D12 and an NVIDIA adapter
BCON_EXPECT_RENDERER=NVIDIA tests/automation/gpu-bench d3d12
```

For visual review, install Noto Sans CJK and prepare the pinned
`work/qemu/mono.ttf` with the QEMU runner. Set `BCON_TEST_TEXT_DIR` to a
fresh directory when running the benchmark. It writes `r8-{12,14,16,20}.png`
and `lcd-{12,14,16,20}.png` after timing. The four bands use white, pale
gray, black and navy backgrounds. These are regular, unshaped glyphs with
Light hinting and the Default LCD filter. The fixed LCD suppression values
are 0.75 on light and 0 on dark backgrounds. Compare with a guest capture
for shaping, styles and per-cell suppression. `BCON_TEST_TEXT_PNG` still
writes the original three-size horizontal LCD sample to a single file.

For another driver, use `tests/automation/gpu-bench auto` and check the
printed GL renderer. Set `BCON_EXPECT_RENDERER` to require a substring.
The WSL launcher preloads the D3D12 libraries for driver cleanup at exit.
The test creates a 1024×768 EGL pbuffer and uses bcon's production FreeType
atlas, shaders and instanced renderer. It times a clear, submission of 100
or 3,600 ASCII glyphs and a blocking `glFinish`. After 20 warmup frames
it measures 200 frames per workload and checks GL errors and ink coverage
with a pixel readback outside the timer. It also draws 120 equal-sized
batches of rectangles, both queued and with a finish after each batch,
and checks every rectangle without any scroll copies. The scroll checks
compare both copy and ring rendering pixel for pixel with a full redraw.

The image test changes two 64×40 regions of a 1024×768 RGBA texture.
It reports the size of their bounding rectangle and times a single merged
edit (`bounds`) against two edits passed to the production upload policy
(`adaptive`). It runs four passes in ABBA order, discarding the first four
of 32 frames per pass. Each sample includes texture update, full image draw
and `glFinish`. After each pass it verifies the unpack stride was reset and
compares every pixel with the CPU image outside the timer.

On Parallels ARM64 with virgl, reusing a single instance buffer sometimes
left rows blank or drew a later batch in their place. Even four rotating
buffers failed during repeated runs. The renderer uses 16 on virgl to
allow for host queueing. At 56 bytes per instance the slots together hold
about 3.1 MiB for 3,600 glyphs each, up to 28 MiB at the batch limit.
Other renderers keep a single instance buffer.

The test compares the full framebuffer before and after LCD atlas growth,
compares strided glyph uploads against a full restore, verifies that the
unpack stride is reset, and samples
emoji colors on both sides of a texture expansion. It then checks image replacement
using fresh IDs, a size change and texture cache invalidation. This isolates rendering. PTY input,
frame scheduling, KMS and physical display latency are outside its scope.

### Text and separator review

Run `tests/automation/qemu/test --only geometry unicode row-damage` first
to prepare the guest and debug binary. After changing product code, rebuild
with `cargo build --locked`. Use a fresh output directory for each run.

```sh
source work/qemu/env
python3 tests/automation/qemu/text_review.py work/text-trials/guest-01
GALLIUM_DRIVER=llvmpipe cargo test --locked --bin bcon powerline_outline_instances -- --ignored --nocapture
```

The guest captures the common sample, changes the font size in 2px steps,
and checks the first light box against a cut line and shifted row. It compares
restored rows with the original frame. With Python 3.10 or later, the Unicode
names supply an independent reference for all 64 sextant masks on both
backgrounds. The test checks 19 solid block strips against the cell dimensions
at each size. It also checks the block cursor, restoration, overline,
strikethrough and hidden text. Inspect the cursor and selection PNGs
separately. For the 109 straight box characters the test decodes Unicode
names, checks stroke counts and edge profiles, and verifies cursor damage
and restoration at a mixed corner. It also checks two-cell OSC 66 strokes,
including under the cursor, and samples both blink phases to verify the
sextant background. The GPU test counts submitted instances
for a two-row fixture.

For shaping, use the same regular TTF at face index zero on both sides.
The host prints the raw clusters, IDs, advances and offsets in font units,
inclusive horizontal ink bounds in pixels at 16px, and the resulting grid
slots. Set `BCON_FONT_INDEX` for a different face in the host report only.

```sh
export BCON_FONT="$(fc-match -f '%{file}' 'JetBrains Mono')"
cargo test --locked --bin bcon report_shaping_positions -- --ignored --nocapture
cargo test --locked --bin bcon ligature_boundaries_match_individual_glyph_pixels -- --ignored --nocapture
python3 tests/automation/qemu/shaping_review.py work/text-trials/shaping-01 "$BCON_FONT"
```

Check the family returned by fontconfig before interpreting the output.
The guest records the file hash, shows normal, bold and italic rows, moves
the cursor over arrows and combining marks, checks restoration, then selects
part of an operator and searches for `=`. The host shapes the marks directly
to expose offsets. The normal terminal handles multi-scalar cells in its
separate cluster renderer, so their empty row slots are expected.

For review over SSH, build a self-contained HTML file from an explicit list
of matching PNGs. Use a new directory containing only material for review.
The page includes the full-resolution images, so it also works offline.

```sh
site=$(mktemp -d "$PWD/work/text-trials/site-XXXXXX")
python3 tests/automation/text_review_page.py work/before work/after \
    "$site/index.html" text.png symbols-16.png
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$site"
```

From your local machine, run `ssh -N -L 8765:127.0.0.1:8765 user@host`
with your SSH destination and open [the comparison](http://127.0.0.1:8765/).
Use the arrow keys to switch images at the same position. The viewer labels
the two inputs. For a blind comparison, randomize their order and keep the
key outside the served directory.

### Finding glyphs to inspect

After reading both images at normal size, use `glyph_diff.py` to locate
changed characters. Install Pillow in a local Python environment for PNG
input. Use two unscaled, opaque PNGs with 8 bits per channel and matching
dimensions, text, cell geometry and colors. Each sampled row needs one solid
background that occupies more pixels than any other shade. Keep cursors and
overlays out of the sample.

```sh
python3 tests/automation/glyph_diff.py before.png after.png \
    --origin 8 8 --cell 10 20 --text '警報警察警告 ABC08' --unique --sort shift
python3 tests/automation/glyph_diff.py before.png after.png \
    --origin 8 248 --cell 20 20 --grid 29 1 --sort gaps --limit 0 --json
python3 -m unittest discover -s tests/automation -p test_glyph_diff.py
```

The first example uses 10×20 px cells. `--text` accepts literal line breaks
and counts precomposed wide and fullwidth characters as two columns. Use
`--grid` for fixed rectangles, including clusters and ligatures. The second
example inspects 29 blocks of two cells each, starting on line 13. Reported
rows and columns start at 1 within the sample. Pixel coordinates start at 0
in the full PNG. `--unique` keeps the highest ranked occurrence of each
character. `--limit 0` shows every result.

The tool uses 8-bit luma and reports signed changes from before to after.
Use `--sort` to choose a view.

- `change` ranks by total absolute luma difference divided by 255.
- `ink` ranks by change in summed contrast against the row background,
  in equivalent black-on-white pixels. Both thickness and color affect it.
- `shift` ranks by displacement of the contrast centroid. Positive `dx` and
  `dy` point right and down. A change in stroke weight can move the centroid.
- `gaps` shows decreases first. For every three-pixel-wide strip, it counts
  gaps between horizontal strokes, averaged across contrast thresholds.
  A decrease can indicate merged strokes, lower contrast or shorter runs.
- `edge` compares squared differences between adjacent pixels horizontally
  and vertically, divided by summed squared contrast. Inspect large changes
  for blur, jagged edges and changes in stroke width.

A blank cell has no centroid or edge ratio. The report skips unchanged
positions and ignores color changes at equal luma. It makes no quality
judgment. Confirm each finding in the original screenshots.
