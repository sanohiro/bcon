# Agent Handoff

## Open task: x86-64 and GPU measurements of 2.x

For an agent on the user's x86-64 WSL2 host with QEMU and a usable GPU.
Everything below is in the repository. `work/` is ignored and stays on the Mac.

All 2.x speed decisions since v1.12.1 (`2f7e3cc`) come from ARM64 on an Apple
M1. The notes contain no x86-64 timing, and this round ran the AVX2 paths only
under emulation. Find out whether the changes also help there, fix what got
slower and run the GPU experiments that were waiting for a real GPU.

1. Update `2.x`. Note the CPU, WSL kernel, Mesa version and whether `/dev/kvm`
   and `/dev/dxg` exist. Run `cargo test --locked` natively, as root and as a user.
2. Measure CPU throughput with the host otherwise idle. `replay.py` builds
   both revisions with the release profile and alternates them on one CPU.
   Run each comparison twice, and once with the same revision on both sides
   to see the noise.

   ```sh
   tests/automation/replay.py record
   tests/automation/replay.py compare 2f7e3cc HEAD bench_history_rows bench_terminal_scroll bench_sixel_decode
   tests/automation/replay.py compare 866c2f9 HEAD bench_history_rows bench_screen_redraw bench_sixel_decode
   ```

   Look at these first, because their gains may be specific to the M1:
   - `8a8c1e5` Sixel columns. x86-64 builds vectorize it for SSE2 only. That
     code was read as assembly but never timed.
   - `58a270c` ASCII cell table and `0dc73e7` erasing. Both avoid store
     forwarding stalls and branches seen on the M1.
   - `ee5bbc4` AVX2 decoding of wide characters.
   - `d2e07db` emoji bitmaps (`new emoji` lines, needs Noto Color Emoji).

   ARM64 results to compare with are in [section 7](research/replay-2x.ja.md).
3. If a case is more than 3% slower in the best and median columns of both
   runs, compare the suspect commits with their parents. Fix it without losing
   the ARM64 gain, or record why it stays. A new AVX path needs its NEON
   equivalent in the same change. Ask for an ARM64 check of the result here.
   Code layout alone moved a single case by 7% between two test builds. Before
   changing code for one case, check that a build of another commit agrees.
4. Run the KVM suite, which 2.x has not had yet, and inspect the PNGs. Confirm
   that `result.json` says `kvm: true`. See the
   [setup](tests/automation/README.md) for packages and the first preparation.

   ```sh
   tests/automation/qemu/test
   tests/automation/qemu/test issue58
   tests/automation/qemu/compare --term bcon --bench
   ```

   `--bench` includes key latency (`typing`). Run it on `2f7e3cc` as well, from
   a second clone with its own `work/qemu`.
5. Run the GPU experiments. This is the main reason to use that host: the Mac
   only has llvmpipe and Parallels virgl, and they disagreed. Take a baseline of
   both revisions first, with the expected renderer set to the adapter in use.

   ```sh
   BCON_EXPECT_RENDERER=NVIDIA tests/automation/gpu-bench d3d12
   tests/automation/gpu-bench llvmpipe
   tests/automation/qemu/check virgl
   ```

   Then try each candidate against its parent, in `src/gpu_bench.rs` first:
   - Scattered damage. From five changed spans on, `BlitHistory` copies the whole
     screen. One scissored band from the first to the last changed row took
     about half the time on llvmpipe but was slower on virgl. See
     [section 2](research/speed-2x.ja.md).
   - Glyph instance buffers in `lcd_renderer_instanced.rs`. virgl rotates 16
     buffers, others refill one with `glBufferData`. Rotation with
     `glBufferSubData` did not help on virgl or llvmpipe. Compare it again, and
     mapped ranges with fences, where the GPU runs asynchronously. See
     [section 4](research/structure-2x.ja.md).
   - Atlas growth. When new glyphs pass the end of the texture,
     `LcdGlyphAtlas::upload_if_dirty` doubles its height and uploads every row
     again, up to 4 MiB in grayscale and 12 MiB with LCD. Compare with copying
     the old texture on the GPU.
   - Uploads of new glyphs. Damage is merged into at most two rectangles and
     sent directly. Compare more rectangles and alternating pixel buffers on a
     first screen of Japanese text and on single new glyphs.

   The [GPU table](research/reading-list.ja.md#gpu-描画と合成) names the
   upstream sources and further ideas. Report p50 and p95 with `glFinish`
   and the CPU time of submission separately, in ABBA order, and check that pixels
   match. If renderers disagree, choose by renderer automatically. Do not add
   settings. D3D12 and virgl are translation layers and do not settle native
   Intel, AMD or NVIDIA displays, so name the renderer with each number.
6. Write the results, including rejected trials, to `research/x86-2x.ja.md` in
   Japanese. Link it from the [reading list](research/reading-list.ja.md),
   replace this section with the outcome and push `2.x`. Do not tag or release.
## 2.x performance research, December 31

Resume on `2.x` when requested. Check `git status -sb` and the branch tip first.
No pending edits or running benchmarks on the Mac. Older entries below are historical.

- Goal: use the [OSS source list](research/reading-list.ja.md) to improve existing
  performance. Read the linked experiments before repeating a trial. Investigate
  one candidate, implement and benchmark against its parent, check correctness,
  keep the change if worthwhile or record the rejection, review and commit,
  then repeat until the user stops or no meaningful gains remain.
- The [latest round](research/replay-2x.ja.md) starts at `866c2f9` and replays
  recorded programs: erasing, ASCII cells, Sixel columns and emoji bitmaps.
  The rounds before it covered [text and controls](research/recordings-2x.ja.md)
  and [frame preparation](research/frame-2x.ja.md). All list rejected trials.
- No candidate with a likely gain is left in this environment. Atlas growth and
  upload waits need a physical GPU. Startup is already covered in
  [performance](docs/performance.md).
- 826 unit tests and two CLI tests pass in debug builds on Linux ARM64, as root
  and as a user with umask 002, and as root on emulated x86-64 with AVX2.
  Screenshots on Parallels match `a2b020a`. Not run: x86-64 hardware, key
  latency, physical GPUs and the KVM suite. The open task above covers these.
- Local scripts in `work/round6`: `build [-q] NAME [REV]`, `fullbin NAME [REV]`,
  `pair A B "FILTERS" ROUNDS`, `screen.py LABEL=NAME`, `debugtest`, `x86test`,
  `fuzz [SECS] [SEED]`, `fuzzrev REV RUNS` and
  `costpair A B "scroll type log ink"` for CPU per frame on tty8. The quick profile
  hid an 18% emoji regression, so confirm results with the full profile.
  Do not run tests during a measurement. Parallels is allowed. The guest is
  back on tty2. Keep its installed bcon intact. The portable replay tool is
  `tests/automation/replay.py`.

```sh
cargo test --locked --release --bin bcon bench_history_rows bench_screen_redraw bench_terminal_scroll -- --ignored --nocapture --test-threads=1
```

## Source audit of December 25

Branch `fix/audit-dec25` from 61b5140, including PR #93. Nine areas were
audited and each confirmed defect has a fix. See the changelog and commits.

Docker ARM64: 718 tests pass as root and as a user, plus 19 font and llvmpipe
tests. Not run: the KVM suite including issue58, physical displays, and an
fcitx5 failure while typing.

Left as is: a shell that ignores SIGHUP survives logging out of a shared login,
because the hangup also ends its supervisor. drm-ffi 0.7.1 trusts the count of
its second GETRESOURCES call, so a connector added in between is read from
uninitialized memory.

## Text rendering experiments of December 23

The integrated changes cover decorations, emoji fallback, sextants, eighth
blocks and straight box strokes. See the [progress log](docs/text-plan/progress.ja.md)
for remaining trials. Refresh comparisons against current main before resuming.

## Memory use after 1.11.0

Branch `perf/history-memory`, stacked on `fix/source-audit-1.11` (PR #89).
See [measurements](docs/performance.md#december-22-2026-memory-of-history-fonts-and-shaders).
Not run: the KVM suite including issue58, llvmpipe or Intel/AMD displays with
the idle shader compiler release, and recovery from a lost GL context.
Release builds of the extended random row test passed 20,000 seeds.

## Source audit after 1.11.0

Branch `fix/source-audit-1.11` from 86e5d95. Five rounds of audit, fix and
review ended with a review and random tests without new defects. See the
changelog and commit messages. The user rejects restricting features for
security: appearance, speed and convenience come first.

Docker ARM64: 672 passed, 25 ignored, plus six llvmpipe tests. Clippy, no-default
features and the x86-64 check pass. On the Parallels guest the release build
was compared with 1.11.0 for text, box drawing, dim text, accents, Sixel,
mpv, Vim and Japanese input with real fcitx5. PTY throughput and full-screen
redraw times match 1.11.0 (about 110 MB/s, limited by the guest PTY).

Not run: the KVM suite including the issue58 release gate, physical displays,
the display color reset after a real compositor, a login through the changed
`bcon@.service` unit, and a real fcitx5 crash. The capability change was
checked with systemd-run and the unit's old and new settings.

Left as is:

- Strikethrough and underlines are missing on box and Powerline cells.
- Selection and search tints are opaque over images with z < 0.
- `terminal.ime_disabled_apps` is parsed but has no effect. CLAUDE.md still
  lists automatic IME disabling as a feature.
- Safe mode does not clear display colors left by another compositor.

## Parallels display recovery

Branch `fix/parallels-display-recovery` from c4ed1b2. On 2026-12-18
both main and v1.9.1 reproduced black captures on fixed 1080p VT return
and incorrect virgl scroll pixels. Virtual connectors get one extra
presentation 200 ms after resume, reconfiguration or recovery. The text
renderer rotates 16 buffers on virgl. See [offscreen GPU timing](tests/automation/README.md#offscreen-gpu-timing).

On the Parallels ARM64 guest the initial fix passed six idle 1080p
returns before input, 50 virgl runs and all 57 adapted VT cases,
including 120 paced scroll frames and a two-minute stress test.
Rust passed (370, 17 ignored), plus 14 optional tests with llvmpipe and
57 Python tests. Review extended the repaint to automatic probe fallback
and marked terminal content dirty to prevent an unchanged overlay from
skipping the flip. Physical hardware, direct scanout and the KVM issue58
release gate remain untested. No release requested.

## Pointer response during output

Same branch as pointer recovery. See [performance](docs/performance.md#december-17-2026-pointer-response-during-scrolling)
and `tests/automation/qemu/test pointer-latency`. Only pure hardware
cursor motion can now coexist with PTY scroll batching. The last release
build is uninstrumented. The benchmark uses a separate temporary tree.
Rust passed (359, 17 ignored), ARM64 cross-check passed. The new KVM
tests cover ordered drag reports, sixths of a notch, hotplug bursts and
invisible clicks. See [known guest limitation](docs/tty-reliability.ja.md#高負荷時のポインターと出力の再構成)
before combining forced Virtio connector changes with S3. The kernel
also stalled without bcon. No release requested.

## Pointer recovery

Branch `reliability/pointer-recovery` from 748677d. See
[interrupted pointer interactions](docs/tty-reliability.ja.md#マウスとタッチパッドの中断と復旧).
KVM passed console-recovery pointer, gpu and cursor, console-input,
console-session, console-sleep, rotation and the default suite. Rust tests
passed (358, 17 ignored), as did 38 Python tests and ARM64 cross-check.
Physical Bluetooth, hovering touchpads, high-rate USB and real GPU resets
remain untested. No PR or release requested.

## Console recovery validation

Branch `reliability/console-recovery` from 8d040a6. See
[console reliability](docs/tty-reliability.ja.md#障害後のログインと画面の復旧)
and `tests/automation/qemu/test console-recovery`. No release requested.
The startup limit counts manual starts. Install both unit templates. Use
the native autovt provider so Fedora does not run two logins. Rootless
seat revocation ends the session. EGL recovery assumes a usable display
and GBM window. Physical GPU reset and ARM64 runtime checks remain.

The user shortened the soak. Both guests and the monitor are stopped.
The nonzero day run exit codes reflect intentional interruption during
idle time. See work/tty9/day.log and candidate-day.log for 28 and 18
completed cycles. No 24-hour claim. The candidate preceded the final
retry pacing and service interval changes. The later code passed all
51 default QEMU cases, session, input, media, sleep, guest unit, fault
checks, cargo test (356 passed, 17 ignored), no-default and ARM64 checks.

## Review and RPM console follow-up

See [RPM comparisons](docs/tty-reliability.ja.md#rpm-版の-vt-競合と-selinux-環境の電源操作).
The service conflicts with the same VT's autovt provider after Fedora 45
reproduced two simultaneous logins with kmscon. Verified both start orders.
The root-only RPM login entry point fixes the missing primary seat on
Fedora 45, Leap 16.0 and Tumbleweed 20261210. Compare work/tty7/*-policy
with work/tty8/*-v2 and *-power. All three KVM guests with SELinux enforcing
reported seat0 and VT2, matched native power policy and powered off as the
login user. Keep the environment allowlist and domain transition. No PAM
or polkit changes. Additional panes remain independent on SELinux. Debian shared login passed Zsh and Fish. All
four guests passed an IME user change during composition. A service logout
now drops private buses and ignores pending connections from the old login.
Tests console-input and console-session cover the new regressions.

## Automatic shared service login

On fix/console-reliability after 598e380, the user requested good defaults
without profile edits or more settings. The service checks for util-linux
login --shell and uses its own fixed path to start the user supervisor.
The profile hook and --session-shell flag are gone. Keep older login,
restricted accounts, root and SELinux on the existing path. Read
[scope and results](docs/tty-reliability.ja.md#サービスのログイン共有).
Rootless startup is unchanged. Use console-media with the base login
and console-session with the pinned login executable in the disposable
guest. See work/tty5 for the 2.41.5 and 2.42.4 comparison and poweroff,
work/tty4 for earlier supervisor lifecycle tests. Bash and Dash passed
the automatic handoff. See the follow-up above for the other shells and distributions.
See [legacy login experiments](docs/tty-reliability.ja.md#古い-login-で設定なしに共有できるか) and work/tty6. Do not ship the profile or mount namespace prototypes.
Rust passed 355 tests (17 ignored), plus no-default-features, 51 QEMU
cases, console-input, console-session, console-media, console-sleep and
--guest-unit. Clippy completed with existing warnings. No release requested.

## Console input and username wait

Completed the greetd, kbd and Weston review on `fix/console-reliability` after
7e43094. See [TTY results](docs/tty-reliability.ja.md#ログインと入力の追加検証)
and [pinned sources](docs/implementation-references.ja.md#コンソールの追加調査).
The login prompt now rejects splits and tabs until a non-root login is identified.
By default service splits use separate PAM sessions. Read
[plan 02](docs/console-plan.ja.md#s02) before changing login ownership or
logout semantics. Do not copy seat or session variables to another login.
Local captures and guest scripts are in work/tty3. Rust passed 351 tests
with 17 ignored. All 51 default QEMU cases, console-input, console-media,
console-sleep and --guest-unit passed. No release requested.

Keep username collection separate from authentication. The service's primary
PTY waits in canonical mode, then execs login. SELinux keeps the system
login prompt. Do not run agetty on the PTY without checking stty flags.
The experiment lost IEXTEN and ECHOCTL and enabled IXOFF. Kernel input
fallback is limited to the service's verified VT. The rootless path keeps
libseat in charge. Real multi-seat, non-Debian keyboard
defaults and driver fault injection need separate verification.

## TTY reliability and suspend

Completed on `fix/console-reliability` after b4805b2. See the
[TTY review](docs/tty-reliability.ja.md) for scope and hardware follow-up.
KVM reproduced black rootless output with working PTY input after S3 and
s2idle. The final `console-sleep` run passed active s2idle and S3 and a
second guest's S3 on tty3. `console-media`, the 51 default cases, guest
user/login/seat and 345 Rust tests passed (17 ignored). Local artifacts
are under `work/tty` and `work/qemu/console-sleep-c_95it1n`. The guest
could not hibernate. This work adds no screen locker or policy changes.
No pending release.

## Earlier console reliability and everyday use

Implementation on `fix/console-reliability`, based on `983c19e` (PR #74).
See the [decision log](docs/console-plan.ja.md#results) and
[reference guide](docs/implementation-references.ja.md). No pending release.
The optional terminal settings `inherit_cwd` and `confirm_close_tab` both default
to false. Automatic OSC 133 output selection was rejected after replaying
real bash and zsh output with and without a trailing newline.

The service still creates independent PAM sessions for authenticated
splits. In a disposable VM, the first login had seat0 and CanPowerOff=yes.
The split required authentication even after the original shell exited.
A short StopIdleSessionSec could end the first login while the second
was busy. Do not copy seat credentials or forward activity across logins.
A shared PAM lifetime would require separate design and review.

Test artifacts are local to this machine under `work/reliable/` and
`work/issue58/console/`. The tracked QEMU tests cover search paste,
Mozc search, stalled Fcitx5, hotplugged keyboard LEDs and session teardown.
Rust passed 342 tests with 17 ignored. QEMU passed all 51 standard cases,
guest-unit, console-media and both separate IME timeout cases. After the
final mark lookup and libseat changes, the 12 related QEMU cases and Rust
suite passed again. See docs/performance.md for the 24-run history comparison.
Physical LEDs, Parallels, ARM64 and other PAM stacks still need testing.

## Earlier work

PR #40 merged at `d9522d0`. The
[native AArch64 checks](docs/performance.md#aarch64-neon) passed on
Parallels. Keep stock mpv shared-memory measurements, physical GPU and
trackpad tests, and the long run open. See the
[Japanese checklist](docs/roadmap.ja.md).

## Previous main baseline

main (pushed) has the source-review work (PR #38,
683e387) and fix/kitty-spec-gaps (9f910b8); no release or tag yet. Both
are in CHANGELOG Unreleased. Docker `cargo test --locked` on main: 165
passed. PR #30 work finished earlier: merged
as #31 (d1185a4), released as v1.6.0 (2026-12-06), #30 closed.

## PR #38: fix/source-review-bugs (Claude Code, merged 2026-12-11)

20 commits on main (d99e5a4..e91744f): VT/pane/wide-char bug fixes,
render/input/drm/pty perf work, image redraw fixes (63015c6: a new
placement now marks its rows dirty, which fixed yazi Sixel previews), and
opt-in latency logging (`BCON_LATENCY=1`, src/latency.rs).

- Tests before review fixes: Docker `cargo test --locked` 123 passed.
- Parallels (virgl) live checks: perf changes, IME, split panes, Kitty
  animation off-screen, yazi previews, no flip timeouts.
- Measured key-to-screen latency: shell 1.3 ms, vim 2.3 ms, IME preedit
  2.7 ms median (fcitx5 round trip ~1.4 ms). perf: bcon ~1% CPU under
  heavy output, mostly Grid::scroll_up row clone/clear; not worth changing.
- The VM runs the main 81cd8e0 build (both merges) at /usr/local/bin/bcon,
  without the latency drop-in. Live-checked 2026-12-12: output, colors,
  Sixel/yazi, split panes, Kitty animation, IME, scrollback; no warnings.
- Helper scripts live in work/t/ (gitignored).
- Code review (high, main...HEAD) fixed in f820f37 and e91744f: EBUSY on a
  retried flip now falls back to a modeset, a completed flip resets the
  timeout count, image pixel offsets count toward visibility, SAFETY
  comments added. Not fixed: a flip completing between `discard_events`
  and the next `page_flip` could still be taken for the new flip (drm-rs
  fixes user_data to the CRTC id); documented in scanout.rs.
- Tests after fixes: Docker 124 passed. The scanout changes are not yet
  live-tested (flip timeouts did not occur on the VM).
- Pre-merge VM check of the final build: output, colors, Sixel/yazi,
  split panes, Kitty animation, IME, scrollback all fine.
- Known, not a regression: rapid `prlctl capture` while a Kitty animation
  runs returns a partly drawn frame about 6 in 90 times, on both main and
  this branch. Likely a capture artifact; on-screen flicker not confirmed.

## Branch fix/kitty-spec-gaps (Claude Code, 2026-12-12; merged into main as 9f910b8 and pushed)

Spec audits and fixes, one commit per area (see CHANGELOG Unreleased):
Kitty graphics (50b1004, 745f258, 9f0d358), Sixel (f94d584), OSC
(b0b1c8b), emoji/grapheme handling (3040e6d), CSI/ESC/DCS (8f1920c).
Docker `cargo test --locked`: 165 passed after 60cfef2, no compiler warnings (clippy is
not installed in the bcon-test image).

Emoji tables are generated from Unicode 16.0 emoji-data.txt and
emoji-variation-sequences.txt (src/font/emoji.rs). Text-default
pictographs above U+1F000 (U+1F5A5 ...) are one cell and drawn from the
emoji font when the cell has no IS_EMOJI flag.

Live-checked on the Parallels VM (virgl, 2026-12-12, build 0a49165):
img2sixel and Kitty a=T at native pixel size; main-screen images restored
after vim; emoji widths and clusters (😀 🖥 👨‍⚕️ ✌🏽 🖐🏽 ©️ 1️⃣ 🇯🇵 ❤️ a🏽);
block cursor over U+6F22 and U+1F600, z=-1 above and z<INT32_MIN/2 below a
non-default background (opaque); mpv --vo=kitty playback; yazi Sixel
preview switching. Seen once and not reproduced: one mpv frame showed only
its top 24 px. Sixel P2=0/1 and DECGRA aspect 2:1 checked afterwards
(work/t/p2.sh): background fill, transparency and doubled height as
expected. Not checked: indexed images, URXVT mouse (barely touched on
this branch, rarely used).

## Kitty graphics: possibly intentional spec deviations (investigate later)

Found while auditing against the kitty graphics spec (2026-12-12). Decide
whether each is intentional before changing anything.

- Ordinary placements now survive text writes and partial erases. The KVM
  kitty case checks clipping in both directions within vertical margins.
  C=1 overlays still use screen coordinates. Relative placements with a
  virtual parent remain unsupported.
- Fixed: `ESC[2J` used to keep C=1 placements. It now clears every
  on-screen image as kitty does (screen.c erase_in_display ->
  grman_clear); scrollback images and virtual placements stay. mpv sends
  `ESC[2J` only on reconfig, so playback is unaffected. C=1 placements
  are still screen-relative and do not scroll with the text, unlike
  kitty (investigate later). Live-checked on the VM with build
  60cfef2: z.sh C=1 images vanish on `clear`; mpv --vo=kitty plays. The
  first mpv run after reinstalling stayed black for its whole 8 s (the
  recorded byte stream replays fine and later runs played), so it looks
  like a cold start, not the ED 2 change.

## Sixel: possibly intentional deviations (investigate later)

Found while auditing against xterm's graphics_sixel.c (2026-12-12).

- Cursor after an image: bcon moves to the row below the image, column 0.
  xterm leaves it on the image's last row at the starting column (the app
  prints one newline). bcon's choice avoids landing on image cells, which
  text writes would erase. Mode 8452 places the cursor beside the last row.
- P1 (aspect ratio macro) is ignored, as foot/WezTerm do; xterm doubles
  pixel height for P1=0/1 without raster attributes.

## OSC: possibly intentional deviations (investigate later)

- X11 color names (`OSC 11;black`) are not accepted; only rgb:, rgbi: and
  # specs.
- OSC 52 data that is not base64 clears the clipboard (xterm); bcon
  used to ignore it. Valid base64 that is not UTF-8 is still ignored.
- OSC 7 directory and OSC 133 prompt marks are parsed and stored but
  nothing reads them yet.
- Raw C1 bytes (0x9D OSC, 0x9C ST) are not recognized in the VT path
  (UTF-8 stream), but the Sixel/APC fast path accepts 0x9C as ST.
- OSC 99 answers only p=title,body,close; icons, buttons and p=alive
  are not supported.

## CSI/ESC: possibly intentional deviations (investigate later)

- SGR 21 turns bold off (Linux console behavior); xterm, kitty and
  ECMA-48 make it double underline.
- XTWINOPS 20/21 (report icon label / title) are not answered; xterm
  disables them by default because they can inject text.
- DECSTR also resets Kitty keyboard flags, modifyOtherKeys, DECSCNM and
  the cursor shape; entering the alternate screen resets SGR, leaving it
  restores DECOM/IRM/DECSCNM/DECAWM. xterm keeps modes across screens.
- The initial cursor is a steady block, but `CSI 0 SP q` gives a blinking
  block.
- DECKPAM/DECKPNM (application keypad), ?9 X10 mouse (press only),
  DECCOLM and the DEC locator are not implemented.
- DECSC does not save the pending-wrap state; SCOSC saves only the
  position (xterm saves the same state as DECSC).

## Emoji and Nerd Font: left as is (investigate later)

- VS15 (U+FE0E) does not narrow an emoji to text presentation; it stays
  two cells and in color.
- Nerd Font icons are drawn at their natural size and may spill into the
  next cell with non-Mono Nerd Fonts; Powerline U+E0B8-E0D4 are drawn
  from the font, not generated to fit the cell.
- A full emoji atlas falls back to monochrome for the rest of the frame.

## Follow-ups from PR #30 (not started)

- Kitty CSI u: use the unshifted key for Ctrl+Shift+punctuation (now legacy)
  and the Latin key for Ctrl+letter on non-Latin layouts. The IME
  ForwardKey path has no keycode, so the base keysym must be remembered.
- Key repeat filter: decide modifiers by keysym (`ctrl:nocaps` Control
  repeats today).
- fcitx5: Shift-tap drops the pending preedit (also in released bcon).
- AltGr no longer counts as Alt (VT switch, alt keybinds); intended, revisit
  if users complain.
- Testing on Parallels: tests/automation/prl_checks.py drives the VM from
  the Mac; see tests/automation/README.md for its caveats (dropped keys,
  CapsLock desync). CapsLock across a VT switch and Shift+Middle paste were
  never tested on a TTY.

## User direction

- Prioritize stability and focused bug reviews with reproducible tests. Defer
  issues #5/#6; leave #19 unchanged unless instructed otherwise.
- Operate via Codex started over SSH on the Linux test machine, whether Parallels
  or physical hardware. Use actual bcon input/captures for feature/app checks.
- All commit, PR, release and issue messages must be English.
- Follow the current branch push, tag and release rules in `CLAUDE.md`.

## Completed in this working tree

- tests/automation/probe.py: read-only environment inventory.
- input_helper.py: sudo bootstrap opens uinput and pins the target bcon PID;
  drops UID/GID, then serves bounded keyboard requests on a private Unix socket.
  Peer UID checks, release-on-interruption, VT/process guard, and cleanup.
- bcon-test-input shell launcher, symlinked into /home/hiro/.local/bin; works
  from any directory. No-argument invocation starts helper via sudo for tty2.
- tests/automation/test_input_helper.py: 18 protocol/lifecycle tests passed.
- src/main.rs: moved PNG capture from the content FBO to after screen composition,
  just before buffer swap, within presentation guards. Success flash starts after
  capture. No other product source changed.
- cargo test --locked: 65 passed, 1 hardware-dependent seatd test ignored.
- cargo build --release --locked: passed (CIFS cache hard-link warning in tests).
- User installed binary and restarted bcon: PID 20247, start 12:45:23 JST.
  Installed SHA256 55308c4bf690505d26d0fbc0ab314022360dcc6ec308f0ebc1bc5b97323f41eb.
- Live helper test confirms new PNGs contain tab bar, divider, terminal cursor,
  and 42% progress overlay. Focus, zoom/unzoom and test-tab closure exercised.
  PID stayed 20247 and restart count stayed 0. Original login/shell tab restored.

## Environment and evidence

- Helper remains running in the user's separate SSH session; query status before
  using it and reserve the seat exclusively. It pins the PID, so restart helper
  after bcon restarts. User stops it with Ctrl+C.
- User added [paths] screenshot_dir to /etc/bcon/config.toml. Do not append again.
  Directory /home/hiro/.local/state/bcon-test/screenshots: hiro:hiro, 0700;
  PNG files root:root, 0644, readable by hiro but directory excludes other users.
- Evidence/report: composed-frame-regression.md in that screenshot directory.
  The earlier first-helper-check.md describes the pre-fix run.
- Both focus states have tab-background RGBA (31,31,38,255) at (20,920),
  divider RGBA (76,76,89,255) at (512,300). A fleeting visual suspicion of a
  missing tab bar was disproved by PNG pixel checks; it is not a known defect.

## Limits and possible future work

- CI runs the helper protocol/lifecycle tests and shell syntax check.
- No complete application scenario runner or automatic PNG collector yet.
- Hardware pointer planes are outside screenshots. Rotation, sync-update
  deferral, VT recovery and host-display flicker were not live-tested here.
- Earlier lines move out of view on split/unzoom and reappear on zoom. Observed
  before and after the screenshot fix; separate resize/reflow review candidate.
- Earlier pane-close logs reported SIGHUP/SIGKILL timeouts; not diagnosed here.
- Do not silently expand into rendering refactors or mark these candidates fixed.

## Working tree / publication

- Change includes src/main.rs, tests/README.md, tests/automation/, HANDOFF.md,
  and CI coverage for the input helper. No release or tag is requested.
- CIFS reports all files executable. Use git -c core.filemode=false status/diff
  and preserve tracked modes when staging. The shell launcher needs executable mode.
- Main baseline is v1.5.0, e3751738f4361cea94b081a2ae7b0e3483321d0c.
- Earlier PR #20 merged and v1.5.0 released; artifact checksums verified.
- Issue replies already posted; do not repeat:
  https://github.com/sanohiro/bcon/issues/17#issuecomment-5842086768
  https://github.com/sanohiro/bcon/issues/18#issuecomment-5842088706
