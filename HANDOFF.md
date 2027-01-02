# Agent Handoff

## Active task: none

The January 2 x86-64 review and KVM release checks are complete on 2.x.
See [measurements, test coverage and hardware limits](research/x64-2x.ja.md).
The first key could wait behind fcitx5 focus while Mozc loaded. The initial
user session now prepares an unfocused context during GPU startup.
BCON_LATENCY=1 reports the focus duration separately from key replies.
The [follow-up CPU profiles and input measurements](research/x64-speed-2x.ja.md)
cover x86 glyph placement, shaping, IME focus and AVX2 Sixel decoding.
The startup runner now keeps the guest log and frame if a first-key echo
times out. One baseline warmup timed out under concurrent VM load.
The [PTY pipeline measurements](research/pty-x64-2x.ja.md) cover direct
and relayed reads, styled text, application replays and KVM presentation.
Keep the current relay settings. Both alternatives lost throughput.
The [GPU profiles](research/gpu-timers-2x.ja.md) compare WSL D3D12 and
KVM virgl at 1080p and 4K. Dense emoji draws now grow the index buffer
on demand. The new ignored bench_gpu_timers uses EXT_disjoint_timer_query.
No version bump, release or tag was requested. The remaining main loop split
below is a separate task.

## Deferred: split main.rs before 2.0

On January 2, 2027 the user asked to split `src/main.rs`, where `main()` alone
has 7,412 lines, before the 2.0 release. Looks, keys, settings and speed must
not change. Small commits, the branch stays releasable after each.

1. Done: overlays (search bar, candidates, panel, tab bar, cursor, toasts) are in
   `src/overlay.rs`, drawn through `overlay::Painter`. 120 scenes (software
   rendering) have the same bytes as before, frame times are unchanged.
2. Done: the contents of panes are drawn by `pane_view::PanePainter`, single
   cells by `src/cell_ink.rs`. 168 scenes and the last frames of 900 random
   sessions have the same bytes as before, partial frames match full ones and
   bcon executes 0.02% more instructions in the same benchmark.
3. Done: keys, mouse and touchpad are in `src/ui`. `Ui` holds what input
   changes, `Turn` what stays the same during a turn, and a handler answers with
   a `Flow` that the main loop carries out (font size, console switch, exit).
   4000 random sessions of keys, clicks, drags, wheel, touchpad and gestures
   gave the same state and the same bytes to the applications as the old loop.
   Not reached there: libseat, the hardware cursor, a service as root and a busy
   input method. `src/ui/tests.rs` has the operations to keep.
4. **Open, for another machine:** display switching, resume, VT switches and
   login handling in the main loop. The user wants to do this on a Linux machine
   with KVM, where the QEMU cases can check it. Do not start it here. Run
   `tests/automation/qemu/test` before and after, including `issue58`.

## Startup, input and drawing speed (done)

On January 2, 2027 the user asked for all remaining speed in startup, input
and drawing. Results and rejected ideas are in
[startup](research/startup-2x.ja.md) and [drawing](research/draw-prep-2x.ja.md).
`bench_pane_build` measures the CPU time of 13 kinds of content.

- Reading and parsing: [results](research/parse-2x.ja.md). `bench_recordings`
  replays recorded programs, `bench_styled_output` measures kinds of sequences.
  `Row::blank_tail` counts the erased cells at the end of an edited row. Code
  that writes cells through `Row::edit` must keep it correct.
- Input devices open on a thread after the first frame and on return to the
  console. With direct access as root, all devices open in parallel.
- The main loop passes descriptors that the last wait found quiet, so that the
  seat, the configuration and hotplug are not asked again on that turn. Code
  that adds a descriptor or reads one elsewhere must respect this.
- `startup.py --echo-delay-ms 0` can now lose a key sent at the first marker,
  as input may become ready after the first frame.
- Not checked: a physical GPU, real x86-64 hardware, root as a login service,
  seatd, safe mode, real suspend and the QEMU cases. Run them before a release.

## Features other terminals have (done)

On January 1, 2027 the user asked to work through the
[feature survey](research/features-2x.ja.md) in order of effect, any field.
Adopt what other terminals have, leave out what none has. Kitty 1.0.0 features
wait for its release.

- Done: pointing device settings (`[mouse]`, `[touchpad]`) and
  `keyboard.numlock`. `apply_pointer_settings` in `src/input/evdev.rs` sets the
  configured value or the device default, also on reload. Checked on Parallels
  with uinput devices, every option except `tap_and_drag`, `drag_lock`,
  `scroll_button_lock` and `"edge"`. No physical touchpad was available.
- Done: rectangular selection (`Selection::block`), `Ctrl+Alt`+drag and `Ctrl+V`
  in copy mode. Changing the column count drops a rectangle.
- Done: in the built-in key table, `1` to `9` select tabs (`select_tab`) and
  `,` names one. `Alt` with digits conflicts with shells and chat clients (`SearchState::naming`, `Tab::name`).
- Done: `Ctrl+Shift+O` labels paths, links, hashes and numbers
  (`src/hints.rs`, `Terminal::visible_targets`).
- Done: `notifications.command_finish` reports long commands that finish out of
  sight (OSC 133, `Terminal::notify_command`), on by default.
- Done: `appearance.scrollbar` (on) and `appearance.inactive_pane_opacity` (off),
  both drawn over the finished frame, and the unbound actions `equalize_splits`
  and `clear_history`.
- Done: copy mode selects lines with `V` (`CopyModeState::lines`) and finds
  characters with `f`, `F`, `t`, `T`, `;` and `,` (`CopyFind`).
- Done: the unbound `history_file` action (`src/history_file.rs`) writes the
  history as the session user, through the same helper as screenshots, and
  inserts the path, as Ghostty does.
- Done: a click in a command line moves the cursor (`Terminal::click_prompt`),
  by `click_events` or arrow keys. Checked with bash. Fish and zsh were not
  available on the VM.
- Done: key tables (`[key_tables.NAME]`, `KeyTable` in `src/ui/bindings.rs`) and
  `keybinds.preset = "none"`, requested in issue #156. While a table is active
  its `Bindings` replace the normal ones in the event loop. Decisions and
  checks are in [the notes](research/keytables.ja.md). A table opened during IME
  composition keeps the composed text (checked on the VM).
- The survey has no open item left. Working through it item by item added
  several features that are off or unbound by default. The user rejected that
  approach on January 1, 2027: select features strictly and enable them by
  default, as written in CLAUDE.md.

## Robustness (done)

On January 1, 2027 the user asked to try three ideas from other terminals. See
the [results](research/robustness-2x.ja.md). No setting or key was added.

- `Terminal::mode_owner` keeps the process group that turned on mouse, focus
  or key reports and the modes before. Once its leader is gone and another
  group is in front, the modes return. The alternate screen stays as it is.
- `Grid::edited_row`: while the program in front reads single keys, the input
  line (or the marked prompt) is cut or extended on resize, not wrapped again.
- `src/terminal/random_tests.rs` runs random programs, resizes and user
  actions. `BCON_RANDOM_SECS` and `BCON_RANDOM_SEED` extend it.

## External source review (done)

On January 2, 2027 the user asked to check 171 findings of a source review by
Gemini. 15 were real and are fixed. The others, with the evidence for the
important ones, are in the [notes](research/audit-2x.ja.md). Do not work
through that list again. Not checked on hardware: a driver that refuses VRR
without a modeset, and GPUs whose first overlay plane is below the primary one.

## Own search for bugs and speed (done)

On January 2, 2027 the user asked to look for bugs and speed gains from several
angles, fix them, refactor where it is easy and repeat until a pass finds
nothing. See the [results](research/self-audit-2x.ja.md).

- Partial copies (`blit_rows`) and scroll copies (`scrolling`) in `src/main.rs`
  now also work with a tab bar and split panes. Compare reused with full frames
  after changing either.
- Closed panes get `CLOSE_GRACE`, exit and logout `EXIT_GRACE` (`pty.rs`). The
  process and foreground job of a shared login get `LOGIN_GRACE`, so that its
  supervisor can end the shells first. Repeat such tests under load.
- Approved by the user on January 2, 2027: `Ctrl+Backspace` sends `08` as
  elsewhere, and `bar_goes_on_top` keeps the search bar and the copy mode status
  off the current match and the copy cursor.
- Not run: a GPU, SELinux in force, a real suspend or `/bin/login`, the QEMU cases.

## Motion, previews and memory (done)

On January 1, 2027 the user asked to try four ideas from mpv, Monado,
RetroArch, libplacebo and PipeWire in order. See the
[results](research/motion-2x.ja.md). No setting or key was added.

- `Glide` also follows fingers (`Shape::Follow`). Positions use the time of the
  display refresh from `Pacing::refresh`. The step runs after the flip check.
- `filtered_image` takes up to 8 taps per axis and always spans the whole area.
- `utils::priority::keep_in_memory` locks present mappings after the first
  frame. `trim_heap` unlocks them while it returns memory.
- Rejected: RetroArch's frame delay rule and averaging images in linear light.
- Not checked: a real touchpad, GPU and high refresh rates.

## Settings for 2.0 (done)

The next release is planned as 2.0. On January 1, 2027 the user asked for a
review of all settings and approved these changes:

- On by default: `command_finish`, `confirm_close_tab`, `inherit_cwd` (also
  while the shell runs a program), `hide_when_typing` and the prompt keys
  `Ctrl+Shift+PageUp/PageDown`.
- `src/config/layer.rs` merges the files: `keybinds.preset`, names from 1.x
  (notes in `--check-config`), and a key belongs to the last file that assigns
  it. Presets count as built-in, and key table prefixes follow the same rule.
- Touchpad settings live in `[touchpad]`. `copy_url` opens the labels, the
  numbered list is gone. `appearance.scale` still works but is undocumented.
- The help bar of a key table keeps the order of the file and wraps.
- The user tried the result on the VM on January 1, 2027, kept
  `hide_when_typing` on and approved a key table by default: `bcon` on
  `Ctrl+Shift+P` (`KeyTable::builtin`). Released keys must not change even in
  2.0, so an arrow (or a pane navigation key) still swaps panes in it.
- Not decided: turning `terminal.ime` on when Fcitx5 is installed.
- Not run: the QEMU cases. `url-copy` in `tests/automation/qemu/run.py` was
  rewritten for the labels, and the swap case for the key table.

## How text looks (done)

Requested by the user on January 1, 2027: study how other terminals render
text, adopt what looks better and repeat until nothing is left. Text should
look sharp and smooth to a person. A tiny slowdown is acceptable if the result
is clearly better. Covers English, Japanese, European languages, CJK, Cyrillic,
Nerd Font icons, box drawing, emoji and ligatures. The
[results](research/text-quality-2x.ja.md) list the comparison, the adopted
changes and the rejected ones. All judgments used screenshots, not a panel.

- Ligature pieces: `pieces_join` in `src/font/shaper.rs`. Joined glyphs have
  their own atlas entries, stretched to the rounded cell (`GlyphKey::joined`).
- Underline gaps: `clear_spans` and `keep_line` in `src/cell_ink.rs`.
- Dim text keeps two thirds of its contrast (`faint` in `src/cell_ink.rs`).
- Icons of Mono Nerd Fonts: `widen_icon` in `src/font/lcd_atlas.rs`.
- Generated symbols: `src/drawing/blocks.rs` and `src/drawing/branch.rs`.
- On January 1, 861 unit and two CLI tests passed on ARM64 (root and user) and
  emulated x86-64. The ignored GPU tests match `0893bc5` on Parallels. The
  Nerd Font ones need `BCON_TEST_NERD_FONT`, and the private-use one also
  `BCON_TEST_TEXT_FONT` set to Fira Code. Emoji, variable font and vkms cases
  lacked their fonts or devices on both revisions.
- CPU per frame is unchanged for ordinary text and about 28% higher when
  every row is underlined.
- The user approved a default font size that follows the resolution
  (`Config::font_size`): 16 px up to 1440p, 24 on 4K, also after a display
  switch. A configured `font.size` or `appearance.scale` turns it off.
  Checked on Parallels: 291x71 cells at 4096x2160, 190x53 at 1080p, and
  4K to 720p and back with and without zoom.

## Input speed and feel

Decided by the user on December 31. Claude Code on the Mac is working on it.
The [input survey](research/input-2x.ja.md#実装した結果) has the results.

- Done: candidates 1 to 3 and 6 to 11, the `natural_scroll` fix, a console
  switching race and jerky scrolling during synchronized updates. Pixel
  scrolling through history now copies the previous frame. 856 unit and two
  CLI tests pass on ARM64 as root and as a user.
- Candidate 2 draws continuous frames shortly before the refresh. Typing
  beside steady output on 60 Hz vkms went from 25.6 to 13.9 ms (median). On a
  physical GPU, check that `yes | head -n 1000000` in one pane and typing in
  another stay smooth and that `BCON_LATENCY=1` shows a shorter flip time.
- GPU priority and candidates 4 and 5 (immediate flips and VRR) need a
  physical GPU and display. Nothing else is left to measure on the Mac.
- On December 31 the user tried the Parallels guest and approved two-finger
  scrolling, held keys in nvim and typing. The guest only sees a mouse with a
  high-resolution wheel, so it cannot exercise bcon's own coasting or
  three-finger tab swipes.
- The user cannot try a physical touchpad for a long while. Decision: ship
  the current swipe values and adjust them if people complain. The thresholds
  are in `Gesture::finish` in `src/input/evdev.rs`.

- First appearance of many emoji, kanji or Hangul: the rest of the visible
  rows is prepared on up to four cores (`src/font/helpers.rs`,
  `EmojiAtlas::prepare`). Pixels are identical. On Parallels a new page of
  Japanese text went from 15 to 8 ms, 1,100 different kanji from 40 to 27 ms
  and 200 emoji from 56 to 39 ms. See [the results](research/first-glyphs-2x.ja.md).
  The ignored tests `glyph_batches_match_single_glyphs` and
  `bench_new_glyphs` need Noto fonts and surfaceless EGL. Not run on x86-64.
- PNG images decode with zune-png, 256-color PNGs (nearly all emoji bitmaps)
  with `IndexedPng` and libdeflate, and zlib pixels of known size with
  libdeflate, all in `src/utils/decode.rs`. Everything else
  and all errors use the previous decoders. Zstandard pixels (`o=s`, `o=p`)
  from the unreleased kitty protocol 1.0.0 are new. On Parallels a zlib web
  page of 1920x1080 is ready in 13 instead of 28 ms. See
  [the results](research/images-2x.ja.md). The ignored test
  `png_files_match_the_general_decoder` compares a directory such as PngSuite.
- New emoji take half the CPU time: `Resizer` in `src/font/emoji.rs` reuses
  weights and buffers and adds whole rows in both directions, and
  `linear_coverage` remembers color results. Pixels are identical. The main
  thread no longer waits for the helper threads. 200 new emoji on Parallels
  went from 40 to 29 ms, still more than one refresh.
- Late frame starts (`src/drm/pacing.rs`) pause for one second after an image
  changes, not while any image exists. Typing next to a still photo reaches
  the screen in about 13 instead of 25 ms on Parallels.
- Parallels itself finishes one page flip every 3.0 seconds about 20 ms late.
  See [the frame check](research/pty-2x.ja.md).
- Bulk PTY output moves to the normal-priority reader thread after 64 KiB of
  reads of 2 KiB or more (`relay_output`, `refilled` in
  `src/terminal/pty.rs`). It yields for up to 100 µs between reads instead of
  sleeping. On Parallels an 11 MB RGBA photo went from about 110 to 40 ms and
  a text flood from about 80 to 300 MB/s on a quiet host. Reply times under a
  flood stayed similar. Not measured on physical hardware. See
  [the results](research/pty-2x.ja.md).
- Kitty protocol 1.0.0 also adds verified files (`t=F`, `t=T`, `t=S`), a
  placement key (`k`), reading images back (`a=r`) and rules for resizing.
  bcon has none of them. Wait for a kitty release before deciding.
- The user postponed reliability work (long runs, component failures) and
  the feature candidates below.

Next candidates outside speed are in the [feature survey](research/features-2x.ja.md).
Input device settings come first. The user has not picked one yet.

Repeated the eight x86-64 KVM cases on `7917356` after the swipe, pixel
scrolling and frame timing changes. All passed, as on `0eae2ec`. Inspected
the PNGs and confirmed all five VT releases. See the [input results](research/input-2x.ja.md#x86-64-kvm-での入力とコンソールの確認).
The pointer test now starts bcon@tty4 for the direct VT backend and keeps
the libseat tab and zoom check on tty2. The original test queried the journal
of an unstarted service. With the corrected test, `625a6ae` failed two of
five releases with EINVAL and `0eae2ec` passed all five.

ARM64 rechecks of the commits listed below, on the M1:

- `edc380e` holds up. Scrolling one row at a time is faster for blank (25%),
  Japanese (14%), colored (12%), emoji (9%) and ASCII (5%) rows. Links and
  icons moved both ways between two builds. Plain Japanese bulk output was
  about 4% slower in all three comparisons, at about 1 GB/s.
- `atlas_growth_preserves_pixels_and_framebuffers` passes on llvmpipe and
  Parallels virgl. `bench_gpu_text` completes on llvmpipe with `b450373`.
  Timings of `176e6cd`, `2e180c6` and `c3549cd` were not compared with their
  parents. The one attempt overlapped with a build.

## x86-64 and GPU measurements, December 31

The x86-64 and GPU measurements on 2.x are complete. See the
[Japanese results](research/x86-2x.ja.md) for the environment, ABBA results,
pixel checks, remaining slow cases and rejected experiments. The host was
Ryzen 9 5950X on WSL2. D3D12 and virgl over D3D12 on the RTX 4070 Ti say
nothing conclusive about native Intel, AMD or NVIDIA scanout.

- The ARM64 rechecks requested here are done, see above. No native GPU
  console was available here.
- User and root passed 828 unit and two CLI tests each. KVM passed 62 cases
  and both issue58 modes after the link test fix `1b274d9`. PNGs inspected.
  The virgl app and output groups passed. Stock mpv shm30 failed on both
  revisions. The existing producer patch passed all 120 frames.
- No further GPU candidate stood out on these paths. Keep the measurements
  renderer-specific and compare submission and completion separately.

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
  latency, physical GPUs and the KVM suite. See the subsequent WSL2 results above.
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
