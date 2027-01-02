# Interactive console performance

The target is a console where an editor, an AI coding client, image previews
and background jobs can share the same seat. Measure the visible response
during work and preserve the contents of every frame that the protocol
requires us to present. The [automation guide](../tests/automation/README.md)
describes the fixtures and measurement boundaries.

## December 22, 2026 history search

On x86-64 Linux, the median time to search 20,000 history rows for
`開発中` fell from 4.84 to 3.78 ms. The median increase in process RSS
during the search fell from 1,172 to 764 KiB. Both builds found 20,036
matches. These are 16 alternating runs per build of `bench_history_memory`
in release mode against `03c058e`. RSS includes allocator effects.

A search now uses the grid's 16-bit column range for both ends of a
grapheme and keeps full row indices. Literal searches reuse a matcher
within each time slice and can skip the column map on plain ASCII rows.
Editing a query with no painted highlights leaves the pane contents intact.

For bulk output, the median time in ms for the third 10,000-line batch
of `bench_terminal_scroll` across 120 alternating runs per build was:

| Output | Before | After |
|---|---:|---:|
| ANSI | 1.352 | 1.322 |
| Blank lines | 0.458 | 0.456 |
| ASCII | 0.464 | 0.455 |
| Japanese | 0.875 | 0.758 |
| Emoji | 1.989 | 1.872 |

These timings cover terminal processing only. Small differences can
vary between runs. The tests do not measure key-to-display latency.

## December 22, 2026 memory of history, fonts and shaders

A colored wide or box character, a hyperlink, an erase with a background
or drawing a row left 48 bytes per column in history. Spans now carry
the style, links are stored by range and rows return to the compact form
when they enter history. `bench_history_rows` reports heap per row at
200 columns and output speed with 10,000 lines of history. Medians of
five alternating release runs on ARM64:

| Line | Before, B/row | After | Before, MB/s | After |
|---|---:|---:|---:|---:|
| ASCII, not drawn | 297 | 305 | 548 | 597 |
| ASCII, drawn | 9912 | 352 | | |
| Japanese, not drawn | 472 | 448 | 521 | 540 |
| Colored Japanese | 9911 | 576 | 29 | 305 |
| Colored box and table | 9911 | 576 | 51 | 83 |
| Hyperlinks | 10039 | 688 | 28 | 121 |
| Colored background to line end | 10087 | 448 | 9 | 139 |
| Background left on while scrolling | 9659 | 448 | 55 | 144 |
| Emoji, not drawn | 632 | 576 | 273 | 274 |

Mesa keeps about 9 MB of compiler tables after the last program links.
`glReleaseShaderCompiler` and a trim on a helper thread take 1 to 2 ms
once, in the first idle period two seconds after startup. The screen copy
program is compiled just before, so the first partial repaint does not
rebuild the tables. The color emoji font is mapped instead of read, and a
bitmap entry is checked when it is drawn.

RSS on the Parallels ARM64 guest (virgl, 1024x768) in one instance:

| State | Before | After |
|---|---:|---:|
| Idle after 7 s | 90.2 MB | 81.9 MB |
| After 12,000 colored Japanese lines | 141.8 MB | 90.0 MB |
| After the first emoji | 153.1 MB | 91.2 MB |

Three alternating PTY runs stayed within noise at about 105 MB/s, and
full-screen redraws at 11.8 ms p50 and 13.0 ms p95. Screenshots of styled
text, links, emoji and partial overwrites were identical.

The main font is still read into memory. It is small, used for every
shaped cluster, and a mapped file that is overwritten in place would end
the terminal. Trimming after `CSI 3 J` was dropped: it holds the allocator
for several milliseconds, and compact history leaves little to return.

## December 20, 2026 direct rendering below a fixed header

A program can replace nearly every row without adding anything to
scrollback. Count the rows scrolled outside history since the last
draw. A partial scrolling region qualifies for a direct redraw once
a screenful has scrolled and more than three quarters of the rows are
dirty. The existing single-pane and content checks still apply.
A margin change that only moves the cursor can also stay direct.
A screenful in one PTY pass allows up to 1 ms for trailing writes,
within the existing frame deadline. Isolated region edits stay immediate.

We compared `fda977e` and this change on x86-64 KVM at 1024×768 with
llvmpipe. Each build ran `compare --term bcon --only regionburst latency`
with `BCON_LATENCY=1` on three fresh overlays. We also ran foot and
Alacritty under Weston. The first column of times takes the median
of the three first bursts. The second pools all 33 bursts. Each burst
measures a key through the visible completion marker for 10,000 lines.
The fixture checks the header and the body.

| Terminal | First burst ms | All bursts ms | Worst ms |
| --- | ---: | ---: | ---: |
| bcon `fda977e` | 115.40 | 24.43 | 125.67 |
| bcon direct | 18.15 | 17.68 | 23.60 |
| foot | 30.62 | 24.49 | 30.84 |
| Alacritty | 42.16 | 41.54 | 42.77 |

The bcon logs showed one intermediate framebuffer allocation per guest
before the change and none afterwards in this test. All three new
first bursts finished in 17.12–18.29 ms. Some first-use costs remain.
On the third key after the scrolling test, the old build took 17–19 ms
and the new build took 28–30 ms. The same spike occurred on both builds
when typing started on a fresh terminal. Replacing clipped clears with
solid text rectangles moved the cost into loaded input. Extending that
experiment to partial framebuffer updates raised the loaded key median
to 19.23 ms over two runs. We dropped both experiments.

| Terminal | Key ms | Loaded key ms | Loaded click ms | ASCII ms | Japanese ms | Launch ms | RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| bcon `fda977e` | 12.03 / 12.99 | 13.51 / 19.25 | 13.48 / 14.22 | 17.74 | 17.97 | 486.51 | 121.14 |
| bcon direct | 12.02 / 12.67 | 13.49 / 19.18 | 13.46 / 14.02 | 17.68 | 17.75 | 476.50 | 121.36 |
| foot | 17.61 / 18.80 | 19.41 / 24.47 | 19.60 / 25.65 | 24.52 | 40.86 | 237.36 | 12.62 |
| Alacritty | 18.25 / 19.10 | 20.65 / 33.09 | 20.70 / 33.32 | 42.07 | 36.72 | 327.45 | 129.82 |

We ran `compare --term bcon --bench --repeat 3` separately without
tracing. Desktop clients ran the same input, scroll, listing and burst
cases in three fresh guests each, omitting the intervening sync, buffered
and sustained output tests. Launch measures time to a visible marker.
Weston was already running and its memory is excluded. Input
columns show median / p95 across 300 events per case.
Other columns show medians. QMP capture includes polling delay and
cannot measure physical scanout. Alacritty displayed separate letters
for the flag in the emoji fixture on all three runs. We omit emoji
timings from this comparison.

Loaded key p99 rose from 19.66 to 21.01 ms and the slowest first loaded
key rose from 19.89 to 25.70 ms. Both builds showed all 120 scroll
markers on each run and matched a full redraw. Median idle RSS went
from 121.14 to 121.36 MiB and RSS after mixed output from 170.05 to
170.70 MiB. Release size grew by 1,120 bytes.

A separate startup test alternated binaries for eight pairs per cache
state with no delay before the first input. Cold launch medians were
455.31 and 451.46 ms, warm launch medians 106.23 and 103.04 ms.
First echo took 14.63–14.94 ms across these groups. The small differences
do not establish a startup improvement.

Three additional virgl guests per build ran the fixed-header test,
then input and scrolling. Fixed-header median improved from 42.83
to 26.68 ms. Loaded click median fell from 30.49 to 29.45 ms while
p99 rose from 55.63 to 60.23 ms and the maximum from 64.08 to
111.97 ms. Both builds captured 115–116 of 120 scroll markers per
guest and matched the final redraw. These virtual GPU runs do not
establish physical display latency.

## December 20, 2026 scroll bursts

The first comparison used v1.10.0 (`94b5077`), the integrated tree
(`76c84b9`) and the revised batching policy on x86-64 KVM with llvmpipe
at 1024×768. The five desktop terminals ran under Weston. We ran
`compare --bench` sequentially on fresh overlays, three times per bcon
build and once per desktop client. Input medians and p95 pool 100
events per case per run. Listing and output medians pool 11 key-to-marker
samples per run. Times include QMP polling. Memory covers the terminal
process alone. On a shared desktop a compositor can serve other clients.

| Terminal | Key ms | Loaded key ms | Loaded click ms | Listing ms | Japanese ms | Idle RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| v1.10.0 | 11.84 / 12.71 | 13.27 / 19.60 | 13.16 / 18.50 | 51.77 | 19.72 | 122.70 |
| Integrated | 11.84 / 12.74 | 13.14 / 18.96 | 13.17 / 13.88 | 52.57 | 22.53 | 121.27 |
| Revised | 11.99 / 12.85 | 13.30 / 19.22 | 13.25 / 14.00 | 51.71 | 17.59 | 121.23 |
| foot | 17.13 / 18.87 | 18.96 / 25.16 | 19.20 / 30.35 | 66.40 | 39.40 | 12.49 |
| Alacritty | 17.41 / 18.91 | 20.15 / 31.55 | 20.04 / 31.67 | 65.25 | 35.94 | 130.02 |
| kitty | 33.53 / 34.37 | 41.54 / 51.90 | 41.52 / 56.55 | 82.08 | 39.55 | 170.42 |
| WezTerm | 35.41 / 36.13 | 37.30 / 47.69 | 37.39 / 43.10 | 70.12 | 69.22 | 159.82 |
| Ghostty | 46.36 / 47.39 | 67.26 / 80.59 | 62.18 / 80.43 | 89.25 | 82.42 | 253.57 |

Median input times rose by 0.08–0.16 ms from the integrated build.
Idle key p99 measured 13.74, 19.16 and 19.22 ms across the three bcon
builds. Respectively 3, 4 and 6 of 300 events exceeded 15 ms. Each
build captured all 120 scroll markers on every run and matched a full
redraw. Buffered listings showed partial output 30, 9 and 12 times
out of 33. Synchronized listings showed none. The revised build took
475.51 ms to the first launch marker versus 317.35 ms for foot.
Weston was already running for foot.

The single-pane path still stops batching at one refresh interval or
12 ms, whichever is shorter. After four passes with output still queued,
it waits at most 1 ms for the next write when the queue drains. Spaced
writes retain the 2 ms allowance. User actions, synchronized frame
boundaries and image placements keep their existing handling.

To check the tail of sustained output separately, we ran
`compare --term bcon --only flood mixed cjkburst emojiburst --cycles 8`.
Each guest kept its PTY and history. Across 88 samples the integrated
build and revised policy took 22.65 and 17.79 ms for Japanese, 22.97
and 18.22 ms for emoji. The original release measured 17.76 and
23.31 ms. RSS after the eighth cycle was 149.6 MiB for v1.10.0,
148.7 MiB for the integrated build and 148.8 MiB with both changes.
Fresh runs varied more than this, especially after mixed output.

Scrolling below a fixed header advances no main history. Track that
scrolling for the current read pass and coalesce only while more data
is ready. A separate experiment moving just one deque entry instead
of rotating the region changed the 10,000-line cursor reply from
62.39 and 61.40 ms to 60.33 and 61.01 ms. We dropped that experiment.
Coalescing brought it to 17.03 and 18.95 ms. Each number is a median
of 100 bursts after one warmup, with rows 2–37 scrolling.

The [regionburst test](../tests/automation/README.md) measures visible
completion and checks both the header and the interior rows. In order,
the guest medians were 53.97 ms (integrated), 24.40 ms (revised),
24.36 ms (foot), 24.26 ms (revised) and 24.08 ms (integrated).
Pooling each pair of 11-sample bcon runs, 9 of 22 integrated and 4 of
22 revised samples exceeded 35 ms. The first burst still took 97–99 ms
on the revised build versus 31 ms on foot. This is a small sample with
large run-to-run variation.

## December 19, 2026 input response across six terminals

We ran bcon `dc2a95d`, kitty 0.41.1, WezTerm 20240203, Ghostty 1.4.0,
foot 1.21.0 and Alacritty 0.15.1 in separate x86-64 KVM guests at
1024×768 with software rendering. bcon used DRM/KMS. The other five
used a running Weston compositor. bcon, foot and Alacritty had 100×37
cells, WezTerm 100×39, kitty and Ghostty 102×40. These results include
the whole virtual display path. They cannot isolate renderer speed or
predict physical display latency.

We ran `compare --functional --jobs 4` separately. All 33 bcon checks
passed. For timing we ran `compare --bench` sequentially in pairs
(bcon/kitty, foot/Alacritty, WezTerm/Ghostty). We excluded an interrupted
first run. Each input case measured 100 events from injection until a
changed color strip appeared in a QMP capture. Loaded cases sent 32
lines per batch at up to 120 Hz. Every click required a matching release.
Times are median / p95 in milliseconds. The two throughput figures are
rows/s during typing and clicking. The scroll column counts captured
updates out of 120, a lower bound. The final columns give median time
to see a 10,000-file listing and to see the marker after a key triggered
10,000 lines of Japanese text, each over 11 samples.

| Terminal | Idle key | Loaded key | Loaded click | Rows/s | Scroll | Listing (ms) | Japanese (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| bcon | 11.77 / 12.81 | 13.3 / 19.36 | 13.32 / 13.87 | 3773 / 3777 | 120 | 55.92 | 17.53 |
| kitty | 33.8 / 34.86 | 46.72 / 52.86 | 42.63 / 52.98 | 3473 / 3477 | 81 | 80.46 | 40.08 |
| WezTerm | 36.0 / 36.77 | 37.78 / 43.76 | 37.77 / 44.6 | 3625 / 3627 | 102 | 70.26 | 69.99 |
| Ghostty | 46.78 / 47.84 | 68.02 / 80.16 | 64.16 / 82.29 | 3627 / 3628 | 112 | 95.22 | 81.14 |
| foot | 17.12 / 18.23 | 19.01 / 24.56 | 19.09 / 26.57 | 3762 / 3763 | 120 | 68.12 | 39.23 |
| Alacritty | 17.33 / 18.24 | 22.72 / 31.99 | 20.71 / 32.48 | 3733 / 3738 | 120 | 68.47 | 39.91 |

Each terminal completed all 100 key and click samples per case. We
excluded emoji burst times because the cell checks differed on kitty,
WezTerm and Alacritty. bcon's last scrolled frame matched a full redraw pixel for pixel.
Its plain listing showed partial output in all 11 runs. Synchronized
output showed none. The first visible launch marker took 487 ms for
bcon and 232 ms for foot. The latter excludes compositor startup.
An earlier [scroll batching trial](#scroll-batching-trial) and the
[PTY read experiments](#separating-buffering-from-display-updates)
found no consistent advantage from extending the wait or using a short
settle timer. Retain immediate input handling during output.

### Two-finger response

The [touchpad comparison](../tests/automation/README.md) uses
`tests/automation/qemu/compare --only touchpad`. It measures the first
motion to the first complete wheel report received by the application,
including libinput recognition and each terminal's movement threshold.
It does not time pixels. The guest moves the contacts every 12 ms,
17 times per gesture, alternating directions between gestures. Each
terminal delivered all 40 gestures without a wrong-direction report.
The timing columns are median / p95 in milliseconds. Counts are mean
wheel reports per gesture over 20 attempts at each speed.

| Terminal | 0.4 mm/sample | Reports | 1.2 mm/sample | Reports |
| --- | ---: | ---: | ---: | ---: |
| bcon | 85.48 / 85.773 | 3.0 | 36.77 / 36.938 | 12.0 |
| kitty | 122.38 / 147.296 | 2.0 | 43.06 / 49.86 | 9.0 |
| WezTerm | 49.38 / 49.823 | 13.0 | 25.0 / 25.4 | 15.0 |
| Ghostty | 49.23 / 49.406 | 26.0 | 24.95 / 25.204 | 92.85 |
| foot | 61.21 / 61.502 | 8.0 | 24.72 / 24.878 | 28.0 |
| Alacritty | 110.04 / 110.819 | 2.0 | 49.17 / 49.252 | 8.0 |

A shorter delay can come with much larger scroll distances. In a
separate bcon build we tried emitting the first vertical step at half
a unit, subtracting that step from the accumulator and keeping the
usual threshold for subsequent steps. Against a fresh control, median
delay fell from 85.44 to 61.11 ms and from 36.75 to 24.62 ms. Straight
gestures still sent 3 and 12 reports respectively.

We also moved both contacts five times by 0.6 mm and immediately
retraced the path before lifting them. Over 20 such gestures the
prototype delivered 60 reports compared with 20 on the control.
The prototype sent one step out and two back, the control one back.
Even with the same net movement, a program can act on each step. These
synthetic reversals also show why a return to the starting position
cannot guarantee zero reports. Commit `b50c3cc` later adopted the
half-unit first step for its shorter delay. The table above predates it.

### Local scrolling and diagonal input

Following [kitty's approach to pixel scrolling](https://sw.kovidgoyal.net/kitty/conf/#opt-kitty.pixel_scroll),
bcon moves the history viewport before a full row accumulates. It clips
both ends of the grid and draws one additional row. A paused two-finger
gesture in the 10×20 fixture moved text, Japanese glyphs and a Kitty
placement by the same 11 pixels. The original build failed the
partial-motion check. Selection, search and copy mode retain whole rows.
Lifting the fingers or beginning another interaction aligns to the
nearest row before hit testing.

For a diagonal gesture we moved both contacts by 0.8 mm horizontally
and 1.2 mm vertically per sample for 25 movements, 12 ms apart. With
mouse reporting enabled the guest received 19 vertical and 12 horizontal
wheel events before filtering. After filtering it received the same
19 vertical events and zero horizontal events. Horizontal-only and
vertical-only controls at 1.2 mm per sample each delivered 19 events
on both builds. The filter only applies to simultaneous touchpad axes.
These are synthetic gestures in a KVM guest.

### First draw with grayscale glyphs

The default R8 glyph atlas contains a single coverage value. Compiling
the text shader for that format skips subpixel reordering, fringe
reduction and channel mixing. LCD modes keep their RGB path. Rewriting
only the color transfer functions as vector operations did not improve
startup in a separate six-pair trial.

We alternated ten release pairs against `ca7c62b` on llvmpipe with the
USB tablet and `--echo-delay-ms 0`, excluding the initial pair. Each
entry gives median milliseconds before and after. Shader mode clears
the guest shader cache and keeps the file cache warm.

| Cache | Launch to visible marker | Faster launches | Immediate key to visible echo | Launch to visible echo |
| --- | ---: | ---: | ---: | ---: |
| Fresh shader cache | 161.36 → 154.79 | 9/10 | 14.42 → 14.60 | 175.50 → 169.30 |
| Warm | 105.72 → 104.90 | 6/10 | 14.47 → 14.48 | 120.63 → 119.12 |

The improvement is concentrated in first use. Warm startup and immediate
key response were close. Comparing the functional runs found 49 identical
captures and eight with differences confined to known dynamic regions.
Both live btop views passed manual review. These timings exclude physical
scanout and do not predict the cost of other GPU drivers.

## Repeated output and image updates

We compared optimized builds against `90848ea` in fresh 1024×768 KVM
guests with llvmpipe. Each [probe](../tests/automation/README.md) sent
100 groups and waited for a status reply after each group. The cursor
was hidden. The flip count includes another 100 ms after the final reply.

| Workload | Flips before | Flips after | Exchange before (ms) | Exchange after (ms) |
| --- | ---: | ---: | ---: | ---: |
| Clear a blank line and erase 12 cells | 53 | 0 | 32.76 | 4.80 |
| Rewrite the same status and return to column one | 49 | 0 | 16.35 | 5.79 |

A literal overwrite must match the glyph, width and rendition. The
terminal checks final cursor motion at the end of each PTY batch.
Synchronized updates keep their own frame boundaries. Erases preserve
background, prompt, wrap and image handling. A changed background
still repaints the line.

### Image copies and uploads

Kitty composition reads disjoint rows directly and uses slice copies
for overwrite mode. A 1920×1080 RGBA overwrite avoids an 8,294,400-byte
scratch buffer. A local optimized Rust loop compared staging and copying
each row against copying directly. Median time per overwrite across
11 alternating batches dropped from 39.2 to 17.1 µs at 640×360 and
from 517 to 159 µs at 1920×1080. This measures CPU copies alone.

Editing an existing frame reuses its canvas. Appending a frame still
preserves the base. A cached texture can accept a rectangle only when
its revision and frame match the predecessor of that edit. Skipped
edits, replacement textures and unsupported row strides fall back to
a full upload. In the Kitty guest case the 20×12 patch covers 960
of 9,600 RGBA bytes. The test checks every output pixel, allowing
for linear filtering at the edges. The two image passes share stable
Z order until placement synchronization or resize.

We also ran `--only click --cycles 3` twice per build, reversing build
order for the second pair. The final build with the ES 2 fallback was
then measured for six cycles. Each cycle includes 100 button presses
and verifies matching releases while the guest scrolls about 3,780
lines per second. Percentiles below pool the individual samples.

| Build | Clicks | Median (ms) | p95 (ms) | p99 (ms) | Above 17 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| `90848ea` | 600 | 13.48 | 15.34 | 19.70 | 27 |
| First optimized build | 600 | 13.27 | 18.74 | 20.04 | 39 |
| Final build | 600 | 13.29 | 18.85 | 19.38 | 42 |

The final build had no samples between 16 and 18 ms. Its first three
cycles had p95 values of 19.06, 18.85 and 19.27 ms. The next three
measured 13.82, 14.33 and 13.78 ms in the same guest. A small change
in the share of slower samples moves the 95th percentile between
these groups.

We recorded every QMP capture time in another 100-click run per
binary. The baseline needed three captures for seven clicks and
the final binary needed three for three clicks. All remaining clicks
took two captures. Only the three-capture samples exceeded 17 ms.
On the final binary their median second and third captures finished
at 13.84 and 20.05 ms. This explains the size of the step in the
reported latency. It does not identify why the marker missed the
second capture or separate guest delays from host scheduling.
We kept the input scheduler unchanged. Compare `click_capture_counts`
with `click_latency_ms` in future runs and check hardware separately.

### Rapid Yazi navigation

The debug KVM test presses j four times about 40 ms apart. It waits
for both the highlight on `reverse.png` and the reversed color bars.
Two runs observed 48.6 and 48.7 ms from the last key to that capture.
Once the final row was selected, the preview area was blank for an
estimated 31.6 and 31.9 ms. Each blank observation counts until the
next sample. No sample showed the first image on the last selection.

The focused run logged one Sixel decode and one texture upload between
the initial and final images. There was no duplicate transfer to drop
in this sequence. The guest log placed the upload 2 ms after the final
decode message. Sampling includes application work, guest presentation
and host screen capture. It cannot isolate physical display latency.
The runner records these observations in `yazi-rapid.json`.

### Input under load

In a single mixed run, median key, typing under load and click delays
went from 11.88/13.51/13.35 to 12.16/13.63/13.46 ms. Click p95 was
14.18/14.07 ms at 3,781/3,778 lines per second. The listing took
55.32/55.94 ms and the ASCII flood took 2.47/2.52 ms. RSS after the
flood was 153,072/150,376 KiB. These small differences do not establish
a general throughput or latency improvement.

## Image work, software rendering and IME updates

### Image lifetime and redraws

The PTY parser used to rebuild the set of placed image IDs, look for
orphaned relative placements, prune dirty IDs and check indexed images
after every read. A batch of plain text can still erase images. Check
the placement count, screen, insertion sequence and image count, and
track puts explicitly because one placement can replace another at the
same count. Palette setters separately invalidate indexed colors.

A Kitty command now reports the display effect of its result. A failed put,
a frame appended for later playback and a copy into a different frame
can all leave the screen and its scanout key unchanged. Updating the
current frame still invalidates the texture. The tests edit an inactive
frame, select it and check its pixels, and verify that failed commands
return errors.

Animation deadlines and advances skip unplaced images, placements
outside the viewport and panes hidden by zoom. Virtual placements
only participate while the pane has drawn a corresponding Unicode tile.
A hidden animation keeps its frame. On return it can advance one frame
if already due. Missed ticks are not replayed.

We compared optimized builds with `67926a6` in fresh 1024×768 KVM
guests using llvmpipe. Each probe sends 100 groups with a checked
status reply after every group. The animation group writes and
composes a second frame of an unplaced 1×1 image. The registry
group times ordinary status requests after 128 virtual placements.
See the [probe procedure](../tests/automation/README.md).

```sh
BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe
```

| Group | Frames before | Frames after | Before (ms) | After (ms) |
| --- | ---: | ---: | ---: | ---: |
| Put missing image | 53 | 0 | 73.72 | 5.77 |
| Edit and compose inactive frame | 54 | 0 | 73.60 | 5.70 |
| Status with 128 virtual placements | 0 | 0 | 5.28 | 6.45 |

The registry run includes guest scheduling and did not show a faster
round trip. To isolate parser work, the following test sends 10,000
attribute changes and resets as separate batches with 128 virtual
placements. It compares normal operation with forcing both image
checks in the same binary, alternating 11 batches per variant.

```sh
cargo test --locked --release --bin bcon bench_unchanged_placements -- --ignored --nocapture
```

Median elapsed time for 10,000 batches was 15.31 ms with both checks
forced and 0.90 ms with unchanged placements. This local x86-64 test
excludes PTY I/O and display work.

### Overwriting image rectangles

The overwrite path copies complete RGBA rows with `copy_from_slice`.
This lets the platform copy routine handle wide transfers. The blend
path still computes alpha per pixel. A local optimized x86-64 loop
included allocation and filling of the temporary source rectangle.
For each size we alternated 11 batches per version in ABBA order and
checked the copied bytes. These medians describe the copy loop only.

| Rectangle | Copies per batch | Per-pixel overwrite (µs) | Row overwrite (µs) |
| --- | ---: | ---: | ---: |
| 64×64 | 2,000 | 2.12 | 0.52 |
| 640×360 | 70 | 124.61 | 41.28 |
| 1920×1080 | 8 | 1,255.96 | 592.92 |

### Initial memory and input

On Linux with glibc and llvmpipe, the first submitted draw starts one
background heap trim. The allocator decides which free pages it can
return. There is no recurring trim or change to hardware driver settings.
An earlier experiment restricted the trim to the offscreen warmup
worker. The measured guest finished input setup too early to run it.

The first baseline had 124,980 KiB resident. LLVM and graphics libraries
accounted for most file-backed pages. These measurements use the PTY
worker at startup and include driver allocations. Hardware GPU and
empty-shell measurements are still open.

| Initial mapping (KiB) | Before | After |
| --- | ---: | ---: |
| RSS | 124,980 | 122,960 |
| PSS | 119,466 | 117,459 |
| Heap RSS | 16,072 | 14,080 |
| LLVM RSS | 56,792 | 56,792 |
| Graphics libraries RSS | 13,044 | 13,032 |
| Font files RSS | 1,116 | 1,116 |

The frame probe guests also showed lower initial RSS, from 125,184
to 123,020 KiB. RSS after the mixed workload was 149,664 → 150,376
KiB. The initial reduction need not persist once memory is reused.

Repeated IME notifications skip drawing identical preedit segments
and candidates. Changes to byte cursor, formatting, candidate selection
or paging still repaint. The ownership checks run before comparing
content. A separate trial polled the IME runtime for I/O after each
task. In two runs, median key dispatch including IME was 0.58 and
0.585 ms at idle, but 0.705 and 0.90 ms during Kitty traffic. The
controls took 0.61 and 0.59 ms at idle and 0.73 and 0.625 ms under
load. Keep the default runtime scheduling.

```sh
BCON_STARTUP_TIMING=1 BCON_LATENCY=1 tests/automation/qemu/compare --term bcon --only latency typing listing burst mixed kittyload ime
```

| Median (ms) | Before | After |
| --- | ---: | ---: |
| fcitx5 round trip, 100 presses | 0.439 | 0.429 |
| Key dispatch including IME | 0.61 | 0.58 |
| Input to visible frame | 11.53 | 12.16 |
| Typing during output | 13.95 | 13.64 |
| Listing 10,000 files | 54.37 | 56.56 |
| ASCII burst | 16.65 | 17.98 |

The listing child itself took 38.79 → 41.62 ms. Both runs showed
intermediate frames on all 11 listings. Mozc preedit, conversion and
commit screenshots matched, as did the listing, history and burst.
The timing samples cover ordinary physical keys passing through
fcitx5. They do not establish a speedup in Japanese conversion.

A second pair reversed the execution order and ran only latency,
listing and burst. Initial RSS was 125,072 → 123,092 KiB. Key latency
was 12.05 → 12.06 ms and burst latency was 17.85 → 17.59 ms.
Listing time was 48.44 → 52.09 ms, with child time 35.23 → 38.15 ms.
Both builds showed intermediate frames on all 11 runs.

A separate untraced listing-only comparison used four fresh guests
in baseline, final, final, baseline order. Across 22 samples per build,
median visible time rose from 51.67 to 52.57 ms. Child time rose from
37.09 to 37.44 ms. All 44 listings showed intermediate frames and
the expected final rows. The 0.90 ms difference remains unexplained.
There is no evidence of a listing speedup.

## Empty updates, image storage and idle scans

An application can enter and leave synchronized output without touching
the display. The parser carries pending changes across reads until the
update ends or times out. An empty update no longer holds up following
PTY bytes for a page flip. A skipped UI redraw, such as a resize during
the update, still needs to be presented.

Kitty transfers to an unplaced ID can populate the image registry
without scheduling a frame. Replacing a placed image removes its old
placements and still repaints. Evicting a placed image does too.
Deletes check whether placements disappeared or a displayed animation
returned to its first frame. A missing target leaves the screen alone.

The idle loop remembers when a scan found no blinking text. Subsequent
ticks skip the grid and history scan until text damage or a different
viewport invalidates that result. The cursor timer remains independent.

### Frame counts

We ran `BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe`
in fresh KVM guests with llvmpipe at 1024×768. Each group uses 100
commands, each followed by a device status request and a checked
reply. The transfer pass repeatedly stores a 1×1 pixel image without
placing it. The delete pass addresses a different ID. Timing includes
the guest worker and PTY round trips. Frame counts include another
100 ms after the final reply. The comparison is one run per build.

| Group | Frames before | Frames after | Before (ms) | After (ms) |
| --- | ---: | ---: | ---: | ---: |
| Empty synchronized update | 100 | 0 | 136.35 | 5.74 |
| Unplaced Kitty transfer | 58 | 0 | 79.38 | 7.09 |
| Delete missing ID | 51 | 0 | 68.16 | 6.11 |

The original query and state groups also remained at zero frames.
The probe fails if any group presents a frame.

### Scroll batching trial

We tried raising the upper limit on a scroll batch from 12 to 16 ms,
still capped at one refresh period. Each release ran 11 listings of
10,000 files. Intermediate output was visible in every run.

| Build | Listing visible (ms) | Child process (ms) | Key median (ms) | Parser reply (ms) |
| --- | ---: | ---: | ---: | ---: |
| Previous build (`64e7c5f`) | 52.63 | 38.05 | 12.17 | 2.43 |
| Initial redraw changes, 12 ms | 52.61 | 37.81 | 12.11 | 2.51 |
| Trial, 16 ms | 52.26 | 37.28 | 11.91 | 2.82 |

The host measures the first visible listing including capture overhead.
The child runs on the guest. The small change in listing latency is
within the variation in child time, while the parser reply took longer.
Keep the 12 ms cap and leave the sub-50 ms goal open.

### Final measurements

The final build uses the 12 ms limit. In a fresh untraced guest per
build, key latency (median/p95) was 12.17/12.83 → 12.02/13.56 ms.
The 10,000-file listing took 52.63 → 51.99 ms, with intermediate
frames in all 11 runs on each build. A 10,000-line ASCII burst took
17.74 → 18.24 ms. Listing, history, burst and preview images matched.

The first comparison showed higher RSS after mixed output
(150,100 → 171,728 KiB) and higher p95 input latency during Kitty
traffic (14.22 → 18.56 ms). We ran the final build first in another
pair of fresh guests and repeated the workload twice in each terminal.

```sh
tests/automation/qemu/compare --term bcon --only listing burst mixed flood preview kittyload --cycles 2
```

| Measurement | Before, cycles 1 and 2 | After, cycles 1 and 2 |
| --- | ---: | ---: |
| Listing (ms) | 53.34, 53.12 | 53.94, 53.17 |
| ASCII burst (ms) | 17.64, 17.96 | 17.69, 17.95 |
| RSS after mixed output (KiB) | 149,252, 152,692 | 149,560, 152,904 |
| Input during Kitty traffic, p95 (ms) | 18.81, 14.70 | 15.29, 13.97 |

The first large differences did not repeat. These runs establish
the reduction in redundant frames but no general speedup under load.

The standard idle test samples process CPU ticks over three seconds.
Five cycles gave 0% each time before, and 0.33%, 0%, 0.33%, 0% and
0.33% after. The smallest nonzero reading is one tick.
A separate diagnostic hid the cursor, settled for 500 ms and read
the first field of `/proc/<pid>/schedstat` twice, three seconds apart.
The median main-thread runtime over five such intervals fell from
1.31 to 1.19 ms. The ranges overlap (1.12–2.02 and 0.93–1.98 ms).
The cache skips repeated scans but the samples do not establish
a reduction in total process CPU usage.

## Terminal queries without redraws

Applications often ask for geometry, keyboard modes and colors while
preparing to draw. A reply still goes straight to the PTY. It no longer
requests a frame, clears the selection, or counts as the visible echo of
a key. SGR sets attributes for subsequent text and saving the cursor
only updates saved state. A string terminator arriving in a separate
read also leaves the display alone. A visible change in the same batch
still wins. Color setters handle mixed queries and writes individually.

Input modes, character sets, empty hyperlinks and shell metadata
can change without affecting the displayed cells. Cursor motion uses
the final position after margin clamping. Reapplying the same cursor
visibility, palette override or progress value leaves the frame alone.
A synchronized update still releases earlier writes when it ends.
The main loop handles tab titles and visual bells independently.
Cursor blinking stops requesting frames during scrollback and copy
mode. Blinking text and animation in panes hidden by zoom no longer
schedule frames. The later [image changes](#image-lifetime-and-redraws)
also pause hidden animations.

We compared release builds against `2046d01` in fresh Debian KVM
guests with llvmpipe on WSL2 at 1024×768. The test hides the cursor,
lets earlier flips retire and sends 20 rounds of five requests. Each
round reads the grid size, Kitty keyboard flags, background color,
palette entry 1 and device status. The last request follows an SGR
change and reset. The worker verifies each reply before sending the
next request. Guest elapsed time includes Python and PTY scheduling.

A second pass repeats five groups of controls 20 times. They cover
the cursor, mouse and paste modes, keyboard and charset selection,
empty hyperlinks, and inactive progress and synchronization modes.
A status reply confirms each group was parsed. Each frame count includes
a further 100 ms after the last reply.

```sh
BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe
```

| 100 exchanges | Before (ms) | After (ms) | Frames before | Frames after |
| --- | --- | --- | --- | --- |
| Queries | 70.79, 73.53, 73.06 | 5.46, 5.49, 6.38 | 53, 54, 54 | 0, 0, 0 |
| State changes and repeated controls | 70.93, 71.39, 71.34 | 5.79, 5.48, 5.50 | 53, 53, 53 | 0, 0, 0 |

The median time fell by about 92% in both cases. Each build ran
first in at least one pair. The old build returned the expected
replies but failed the new zero-frame assertion every time.

In a separate run with tracing disabled, the final build ran first.
Key latency was 12.05 → 12.03 ms, listing time 53.36 → 53.77 ms
and the 10,000-line burst 17.82 → 17.96 ms (before → after).
RSS after mixed output was 152,576 → 150,408 KiB. An earlier pair
with only the query changes and the baseline running first saw key
latency rise from 12.11 to 13.18 ms. These samples do not establish
a general speedup for typing or bulk output.

## Printable ASCII scanning

Text and OSC parsing share a scanner for the first byte outside
0x20–0x7e. On x86-64, slices of at least 64 bytes start with one
8-byte word. This catches an early escape or UTF-8 lead byte before
checking for AVX2. The vector path adds one with byte wraparound,
so a single signed comparison rejects control characters, DEL and
non-ASCII bytes. A 32-byte load ending at the slice boundary may
overlap previously checked input. Short slices and CPUs without
AVX2 retain the word scan. AArch64 still uses 16-byte NEON blocks.

We timed the old and new scanners on an x86-64 WSL2 host with
runtime feature detection and optimized Rust builds. Each entry
is the median of 11 batches per version, alternating in ABBA order.
These times measure a single prefix search on a hot buffer.

| Input | Previous (ns) | AVX2 build (ns) |
| --- | ---: | ---: |
| 32 printable bytes | 2.47 | 2.48 |
| 64 printable bytes | 4.80 | 3.11 |
| 80 printable bytes | 5.89 | 3.53 |
| 120 printable bytes | 8.91 | 3.89 |
| 4,096 printable bytes | 300.97 | 91.07 |
| 80 bytes, UTF-8 lead at offset 1 | 1.23 | 1.02 |
| 80 bytes, UTF-8 lead at offset 20 | 2.07 | 2.49 |
| 4,096 bytes, UTF-8 lead at offset 8 | 1.69 | 2.51 |

Starting AVX2 at 32 bytes slowed short lines. Testing the first word
before dispatch also avoids the vector call on very short prefixes.
A stop shortly after that first word still costs more. Both builds
used the same printable input with 0xe3 inserted for the mixed cases.

One untraced 1024×768 llvmpipe KVM run per build compared release
binaries against `e72cb27`. The 10,000-line ASCII burst reached its
visible marker in 17.52 → 17.44 ms and its cursor reply in a separate
test in 2.63 → 2.62 ms. Listing took 52.12 → 51.96 ms. Median key,
typing and click latency moved from 12.11/13.00/13.00 ms to
11.91/13.46/13.38 ms. Initial RSS changed from 124,908 to 125,056
KiB and RSS after mixed output from 158,944 to 150,528 KiB. The
benefit is local to the scanner. The end-to-end differences in this
single comparison are inconclusive.

Shared tests checked every possible byte and compared unaligned
slices of lengths 0–128 with a bytewise reference. They ran on the
AVX2 host and under QEMU user emulation for a Nehalem CPU without
AVX2 and a Cortex-A53 with NEON. AArch64 also passed a Linux
cross-check with tests enabled. See the [native ARM measurements](#neon-benchmarks-on-parallels)
for the same eight inputs.

## Direct RGB decoding with AVX2 and NEON

For uncompressed, chunked Kitty RGB transfers, each group of four
Base64 characters encodes one three-byte pixel. AVX2 decodes eight pixels per
block and AArch64 NEON decodes sixteen. Both write RGBA directly, avoiding
staging the RGB bytes and reading them back during expansion. The
decoder only uses storage already recycled from a previous frame.
A first frame still grows as data arrives. The normal decoder handles
padding, partial pixels, short chunks and CPUs without either extension.

A chunk commits only after its entire alphabet checks out. Rejected
bytes can touch the unwritten tail, which is overwritten or truncated
before display. Tests exercise all 256 byte values at every lane,
compare pixels with scalar expansion, mix independently padded chunks
and cancel a continuation near the end of the buffer.

The AArch64 Linux build passed `cargo check --tests`. The shared
alphabet and pixel test ran with NEON enabled under QEMU user
emulation (Cortex-A53) and [natively on AArch64](#neon-benchmarks-on-parallels).
The following WSL2 and KVM measurements are for x86-64.

On the WSL2 host a release harness replayed 225 chunks per 640×360
frame. It alternated nine samples of 80 frames per implementation on
the same generated pixels. The median per-frame decode and expansion
time fell from 98 to 31 µs. This excludes PTY reads, parsing, drawing
and display.

We compared release builds against `34a686d` in 1024×768 Debian KVM
guests on WSL2 with llvmpipe. With `BCON_VIDEO_TIMING=1` we took the
median of each uploaded frame's decode plus conversion time. Fused
expansion is charged to decode. The final 300 uploads include the
padding frames in the 640 px mpv fixture.

| Workload | Decode + convert (µs) | Main thread read (µs) | Result |
| --- | ---: | ---: | --- |
| 640×360 direct Kitty during input | 150 → 63 | 4,153 → 4,154 | 60 Hz both |
| 640 px mpv at 60 fps | 146 → 59 | 3,197 → 3,313 | 240/240 visible both |

The same comparison measured median key, typing and click latencies
of 12.04/13.50/13.33 ms before and 11.74/13.27/13.20 ms after.
Listing and burst times went from 56.21/17.20 to 51.32/16.64 ms.
Initial RSS went from 125,528 to 125,072 KiB and RSS after mixed
output from 158,144 to 159,604 KiB. These are single runs.

A separate three-cycle comparison with `BCON_LATENCY=1` measured
median/p95 key-to-marker intervals of 12.88/18.35 ms before and
13.06/18.69 ms after. Of 300 keys, 28 and 26 respectively exceeded
16.67 ms. The decoder saves CPU time but the host p95 did not improve.

Changing the PTY read limit was less useful. We compared the default
64 KiB limit with 8 KiB during a direct RGB stream. In Debian KVM on
WSL2 the first 300 keys per build gave a host p95 of 18.35 → 14.68 ms.
Reversing the order for another 400 keys gave 18.75 → 18.59 ms. In
the second run 40 keys exceeded 16.67 ms with the original reader and
45 did so with the shorter reads. We dropped the limit change.

A separate guest probe wrote 923,660 bytes in a single write to a raw
PTY and drained the nonblocking master after the initial ready event.
Over 38 transfers per limit the median was 3.93 ms for 8 KiB and
3.93–4.02 ms for 64 KiB. This Python probe includes scheduling and
copying. It ran without bcon, image decoding or rendering.

### Explicit CPU paths on December 31, 2026

This inventory covers bcon's own runtime dispatch. It excludes
compiler auto-vectorization and dependency internals.

| Operation | x86-64 | AArch64 | Call site |
| --- | --- | --- | --- |
| Direct Base64 RGB to RGBA | AVX2 | NEON | [decode_into_spare](../src/terminal/kitty.rs) |
| RGB to RGBA expansion | AVX2 or SSSE3 | NEON | [expand_rgb](../src/terminal/kitty.rs) |
| DRM channel swap and opacity check | AVX2 | NEON | [copy_rows](../src/drm/video.rs) |
| Ordinary wide UTF-8 | AVX2 or SSSE3 | NEON | [append_wide](../src/terminal/grid.rs) |
| Printable ASCII in text and OSC | AVX2 or 8-byte word scan | NEON | [printable_prefix](../src/terminal/grid.rs) |

All five operations have both AVX2 and NEON implementations. Short
inputs and tails can still use scalar code. The dispatch thresholds
depend on the architecture.

#### Ordinary wide UTF-8 on x86-64

AVX2 and NEON decode eight three-byte characters at a time. AVX2
loads bytes 0..16 and 8..24 so even the final group needs no padding.
It checks the UTF-8 tags and the five ordinary wide ranges before
writing any part of the group. The scalar loop resumes at the first
rejected group, including when a combining mark interrupts a run.
The four-character SSSE3 decoder remains available on older CPUs.

The shared test covers all Unicode scalars encoded in three bytes,
short output buffers and combining marks in each lane. It ran on a
Ryzen 9 5950X under WSL and in a standalone AArch64 test under QEMU
(Cortex-A53). No native ARM timing was taken for this change.

Compared with `22f1bca`, using rustc 1.96.0 and the locked release
profile, we ran `bench_terminal_scroll` in ABBA order for 20 rounds
per logical CPU. Each value is the median of batches 2 and 3 across
40 runs (80 samples), in microseconds per 10,000 lines. This measures
terminal input and scrollback without GPU rendering.

| Case | CPU 6 before | CPU 6 after | CPU 12 before | CPU 12 after |
| --- | ---: | ---: | ---: | ---: |
| CJK | 969 | 841 | 938 | 742 |
| ASCII | 499 | 523 | 470 | 483 |
| Emoji | 2120 | 2300 | 2037 | 2069 |

The CJK case improved on both CPUs. ASCII and emoji took longer in
this test, though neither contains an eight-character wide run.
In `bench_history_rows` on CPU 6 (four ABBA rounds, median of eight
reported flood rates), Japanese rose from 953 to 993 MB/s, ASCII
from 1204 to 1225 MB/s and emoji from 316 to 317 MB/s.

## NEON benchmarks on Parallels

On December 20, 2026, we ran the shared RGB and ASCII tests with NEON
on an Apple M1 in an Ubuntu 24.04.5 AArch64 guest under Parallels.
We then built a standalone Rust 1.94.0 release benchmark from the
functions in v1.10.0 (`94b5077`) and `0ed2ced`. A third variant of
`0ed2ced` disabled just the NEON path under test. We pinned the process
to one of the two virtual CPUs and rotated through all six execution
orders. Each time below is the median of 48 batch averages across two
runs, excluding one warm-up batch per variant and input in each run.

### Kitty RGB decoding

| Decode and expand one frame | v1.10.0 | `0ed2ced` without direct decoding | `0ed2ced` |
| --- | ---: | ---: | ---: |
| 640×360 RGB | 126.04 µs | 127.54 µs | 80.88 µs |

Direct decoding cut the median time by 35.8% compared with v1.10.0.
Enabling it on `0ed2ced` cut the median by 36.6% and reduced the time
in all 48 pairs. Both baselines retained `base64-simd` and NEON RGB
expansion. Each batch replayed the same synthetic frame
80 times, writing 225 unpadded 4,096-byte chunks into recycled RGBA
storage per frame. Before and after each batch we checked every output
pixel against the source RGB and opaque alpha. We also verified that
only direct decoding avoided a staging buffer.
These timings exclude first-frame allocation, PTY reads, parsing and
display. They do not measure playback rate or input latency.

### Printable ASCII prefixes

Both revisions used the same 16-byte NEON helper. The newer scanner
changed how it handles the remaining bytes. Disabling the helper
selects the 8-byte word scan. Times are in nanoseconds per search.

| Input | v1.10.0 | `0ed2ced` word scan | `0ed2ced` |
| --- | ---: | ---: | ---: |
| 32 printable bytes | 2.62 | 3.26 | 1.95 |
| 64 printable bytes | 3.90 | 4.63 | 3.21 |
| 80 printable bytes | 4.19 | 5.74 | 3.57 |
| 120 printable bytes | 5.27 | 8.57 | 4.56 |
| 4,096 printable bytes | 109.00 | 309.99 | 109.23 |
| 80 bytes, UTF-8 lead at offset 1 | 2.10 | 1.29 | 1.94 |
| 80 bytes, UTF-8 lead at offset 20 | 2.60 | 2.92 | 2.28 |
| 4,096 bytes, UTF-8 lead at offset 8 | 2.54 | 1.91 | 2.31 |

Each batch repeated a search on the same buffer of `A` bytes, with
`0xe3` at the indicated offset for mixed inputs. We verified the stop
positions over 50,000 searches per full 4,096-byte batch and one million
per batch for the other cases. The two revisions took about the same
time to scan all 4,096 bytes. The word scan was faster at offsets 1 and 8.

## First draw during input enumeration

While the seat is opening devices, the surfaceless EGL worker now draws
one pixel on llvmpipe using the selected glyph format. This lets the
software rasterizer compile the text pipeline before it receives the
window surface. The worker skips the draw if input is ready, the driver
is different or the necessary BGRA target is unavailable. No USB device
is skipped and presentation still waits for the keyboard.

We alternated release builds against `456291d` in 1024×768 KVM guests
on WSL2 with `--echo-delay-ms 0`, excluding round zero. Times are
medians in ms. All five saved marker pairs matched pixel for pixel.

| Condition | Pairs | First marker | Earlier | Launch to echo | RSS change (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Warm llvmpipe, USB, traced | 14 | 110.46 → 104.85 | 13 | 126.22 → 119.19 | +188 |
| Warm llvmpipe, USB, tracing off | 10 | 107.06 → 105.63 | 7 | 122.10 → 119.72 | +66 |
| Cold llvmpipe, USB | 10 | 456.63 → 450.99 | 7 | 471.32 → 465.69 | +74 |
| Warm llvmpipe, virtio | 10 | 85.26 → 88.52 | 3 | 100.05 → 103.23 | +96 |
| Warm virgl on D3D12, USB | 10 | 145.40 → 142.58 | 8 | 179.19 → 175.48 | +10 |

For traced warm USB starts on llvmpipe, the tablet open still took
56.25 ms. The worker draw took 5.00 ms. Frame start to text drawn
fell from 5.30 to 0.30 ms and input ready to frame retirement fell
from 14.14 to 10.65 ms, improving in all 14 pairs. Guest CPU time
rose from 90 to 100 ms at 10 ms resolution. No worker draw occurred
in the last three conditions. Their timing differences include normal
launch variation. An earlier trial preparing the cursor buffer while
waiting barely changed cursor setup after modeset (2.41 → 2.36 ms)
and made the first marker later, so we removed it.

One separate untraced llvmpipe run per build measured key, typing and
click medians of 11.96/13.27/13.23 ms before and 12.00/13.64/13.43 ms
after. Listing and the 10,000-line burst took 50.93/17.33 ms before
and 52.66/17.78 ms after. Initial RSS was 125,064 → 124,864 KiB and
RSS after mixed output was 153,560 → 149,888 KiB. Both runs showed
240/240 video frames at 640 px with zero Kitty errors. Uncompressed
Kitty input p95 was 18.04 → 18.36 ms, with both senders at 60 Hz.

The first mixed-output comparison showed an emoji median of 3.45 →
9.97 ms over five batches. Reversing build order and pooling 25
batches per kind across five cycles gave 3.90 → 3.97 ms for ANSI,
3.26 → 3.33 ms for CJK and 3.67 → 3.67 ms for emoji.

## Bytes processed during Kitty input

With `BCON_LATENCY=1`, the comparison now pairs each host response
with the guest's first visible change after dispatch. This can be an
image update. Only the host observes the actual color marker.
`pty_bytes` counts focused output parsed after transmission, including
the last parser batch. It does not count bytes already parsed before
the key or measure the kernel queue length.

On warm llvmpipe we sent 640×360 RGB at 60 Hz and measured 100 keys
in each of three cycles. A direct frame carries 921,600 Base64 bytes
plus headers. The worker writes the whole frame before waiting for
another key. Here are per-group medians in ms except for the byte count.

| Host response | Keys | Parsed bytes | Queue | Send | Echo | Render | Swap | Flip |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Within 16.67 ms | 276 | 51 | 0.37 | 0.64 | 0.19 | 0.12 | 1.67 | 0.13 |
| Over 16.67 ms | 24 | 858,175 | 0.34 | 0.76 | 4.27 | 0.21 | 1.73 | 3.35 |

Of the 31 keys with more than 850,000 bytes, 17 exceeded 16.67 ms.
Only seven of the other 269 did. Large transfers and flip timing both
matter. The continuous image test cannot attribute the entire delay to
decoding, and no terminal can display a response the client has yet to
write.

Before adding the byte counter, we tried three reader changes under
the same load. Each row pools 300 presses. All sent 59–60 images/s.
We kept the original reader because none improved p95.

| Trial | Median / p95 / p99 (ms) | Over 16.67 ms |
| --- | ---: | ---: |
| Baseline | 12.97 / 18.57 / 19.32 | 33 |
| Fill larger read buffers during RGB | 12.85 / 18.76 / 19.17 | 45 |
| Retry transient gaps up to eight times | 12.97 / 18.60 / 19.10 | 29 |
| Start the scroll reader on input during RGB | 13.06 / 18.77 / 19.26 | 25 |

We then varied the sender in temporary copies of `compare_worker.py`.
The default fixture remains unchanged. Each guest ran three cycles at
59–60 images/s with the byte counter enabled. For the smaller image
we also moved the host color probe to (150, 100).

| Payload | Base64 bytes/frame | Median / p95 / p99 (ms) | Over 16.67 ms |
| --- | ---: | ---: | ---: |
| 640×360 direct RGB | 921,600 | 13.14 / 18.90 / 19.67 | 24/300 |
| 320×180 direct RGB | 230,400 | 12.84 / 13.56 / 13.93 | 0/300 |
| 640×360 RGB with zlib | 4,052–4,056 | 13.19 / 13.98 / 14.81 | 1/300 |

Both 640×360 image regions matched pixel for pixel for each color.
Clients that control encoding can use Kitty's existing `o=z` support
for compressible RGB. In `kitty_frame`, compress the raw pixels before
Base64 encoding and include the compression field in the first header.

```python
import zlib
data = base64.b64encode(zlib.compress(pixel * (640 * 360), 1)).decode("ascii")
header = "a=T,f=24,o=z,s=640,v=360,C=1,q=2," if pos == 0 else ""
```

Both colors were pre-encoded. These solid images compress unusually
well. The comparison excludes encoding cost and cannot predict live
video latency. The terminal cannot retroactively compress a frame
already on the PTY.

## Streaming vertex buffers on December 19, 2026

UI rectangles, curly underlines, images and emoji now allocate vertex
storage at the first upload. Each upload already replaces the buffer.
This skips 44, 224, 4 and 64 KiB respectively at creation. The index
buffers stay resident. UI drawing now reuses the indices in batches of
256 rectangles. An offscreen test draws a shadow at rectangle 256 and
checks that the foreground at 257 appears over it.

We alternated release builds against `7f4bc21` in warm 1024×768 KVM
guests on WSL2 with the USB tablet, tracing and immediate key echo.
Medians exclude round zero. Both saved marker pairs matched exactly.

| Backend | Pairs | RSS before → after (KiB) | Lower RSS | Marker (ms) | Echo (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| llvmpipe | 14 | 117,598 → 117,292 | 12 | 113.12 → 108.50 | 14.42 → 14.34 |
| virgl on D3D12 | 10 | 90,790 → 90,690 | 6 | 145.99 → 150.29 | 32.34 → 32.27 |

First PTY frame retirement improved in six llvmpipe pairs and four virgl
pairs. The guest CPU median moved from 90 to 100 ms on llvmpipe and
90 to 80 ms on virgl, at 10 ms resolution. The benefit measured here
is lower startup memory. Timing varied in both directions.

One separate llvmpipe run per build measured median key, typing and
click latency of 11.98/13.41/13.38 ms before and 11.88/13.28/13.28 ms
after. Listing and the 10,000-line burst went from 52.00/17.67 to
51.75/17.61 ms. Initial RSS fell from 125,316 to 124,860 KiB. After
mixed output it rose from 150,080 to 152,576 KiB, so the startup
saving cannot be extrapolated to a busy session.

### Input percentiles during image transfers

We ran the new build on llvmpipe with one fresh guest per order and
three cycles per guest. The worker alternates solid red and blue
640×360 images while the host measures 100 key-to-marker intervals
per case per cycle. Each cell below pools the raw intervals across all
three cycles in a single guest. The terminal and PTY stay open between
cycles. Inspect `pooled_latency` in `result.json` or the “all cycles”
rows of the HTML report.

```sh
BCON_LATENCY=1 tests/automation/qemu/compare --term bcon --only kittyload preview --cycles 3
BCON_LATENCY=1 tests/automation/qemu/compare --term bcon --only preview kittyload --cycles 3
```

| Run order | Kitty median / p95 / p99 (ms) | Sixel median / p95 / p99 (ms) |
| --- | ---: | ---: |
| Kitty first | 13.00 / 18.41 / 19.07 | 12.76 / 13.38 / 13.72 |
| Sixel first | 12.86 / 18.28 / 18.80 | 12.79 / 13.36 / 13.71 |

Individual Kitty p95 values ranged from 13.97 to 18.56 ms. The first
100-key sample had five intervals above 16.67 ms. The remaining
samples had seven to nine each. For 100 events the sixth slowest
interval sets the nearest-rank p95. Of 600
Kitty intervals, 37 took 18–20 ms. Reversing order alone did not move
the pooled p95 out of that range. Default rates differ, with Kitty
sending 59–60 images/s and Sixel 30.

For an additional diagnostic guest we changed only the temporary copy
of `compare_worker.py` to request 30 Hz for `kittyload` and 60 Hz
for `preview`, then repeated the Kitty-first order for three cycles.
Both reached the requested send rates. Kitty measured 12.73/17.88/18.94 ms
and Sixel 12.79/13.32/13.93 ms. The difference persisted after swapping
rates. This does not isolate protocol overhead. Kitty transfers the
full Base64 RGB payload and the Sixel fixture encodes repeated colors
as short runs. The measurements also include host capture time.

## Keyboard setup on December 19, 2026

The font lookup worker now compiles the configured XKB keymap first.
It sends the map through a one-slot channel and continues with font
lookup. The input thread retains libseat, libinput and all keyboard
state. It waits for the map after opening the devices and falls back to
local compilation if the worker could not start. This preserves device
enumeration before the first frame. A separate XKB thread raised median
RSS by 220 KiB on traced warm llvmpipe launches and lost seven of twelve
virgl marker comparisons, so we dropped that version.

We compared release builds against `9485bf8` on Debian KVM under WSL2
with the USB tablet, 1024×768 and `--echo-delay-ms 0`. The startup
runner alternated order after one warm-up pair. The table gives host
medians in ms before and after. Virgl used D3D12 on an RTX 4070 Ti.

| Backend and cache | Pairs | Visible marker | Marker wins | Key to echo | Launch to echo |
| --- | ---: | ---: | ---: | ---: | ---: |
| llvmpipe warm | 16 | 112.08 → 110.45 | 11 | 14.34 → 14.52 | 126.32 → 124.49 |
| llvmpipe warm, traced | 20 | 112.54 → 106.46 | 13 | 14.43 → 14.46 | 126.83 → 121.12 |
| virgl warm, traced | 12 | 147.38 → 147.16 | 7 | 32.80 → 31.95 | 179.85 → 180.07 |
| llvmpipe cold, traced | 8 | 452.70 → 447.20 | 6 | 14.67 → 14.79 | 467.34 → 462.31 |

Across all 20 traced warm llvmpipe pairs, the time from device enumeration
to input readiness fell from a median 1.977 ms to 0.027 ms. The keymap
was ready before enumeration finished in every run. Total input setup
fell from 69.68 to 68.59 ms. Warm virgl measured 1.967 to 0.027 ms after
enumeration. Other stages and host capture vary, so the full difference
in marker times cannot be attributed to keymap preparation alone.

Cold llvmpipe input setup fell from 95.27 to 85.67 ms. Font lookup
also starts later, and the interval from input readiness through device
and font initialization grew from 151.00 to 164.33 ms. Only four of
eight cold pairs retired the first PTY frame sooner in the guest.
The saved startup frames matched pixel for pixel in all four comparisons.

A separate bcon-only llvmpipe run measured 100 events per case. Key,
typing under load and click medians went from 12.05/13.48/13.41 to
11.98/13.57/13.41 ms. Listing and the 10,000-line burst went from
53.33/17.64 to 51.96/17.72 ms. Initial RSS was 125,308 and 125,324 KiB.
These runs show no clear change in steady-state input latency.

### Tablet and keyboard timing

The same release (`7f4bc21`) ran ten additional traced warm llvmpipe
launches with `--virtio-tablet`. We used the same binary in both slots,
excluded round zero and pooled the remaining launches. The USB column
uses the 20 new-build launches from the traced warm comparison above.
These are different guest devices. The comparison isolates a wait in
this test setup and does not predict physical hardware performance.

| Median in ms | USB | Virtio |
| --- | ---: | ---: |
| Tablet open | 55.70 | 0.57 |
| Seat assignment including opens | 68.52 | 11.33 |
| Font lookup | 16.23 | 16.59 |
| First visible marker | 106.46 | 88.15 |
| First key to echo | 14.46 | 14.54 |

The tablet moved from event3 to event4. The power button took event3
on the virtio guest. Use the device names in the startup summary to
identify the relevant intervals. GPU initialization runs concurrently,
so the marker difference is smaller than the device wait. Both runs
kept all devices available before presentation.

## Grayscale glyph storage on December 19, 2026

The default grayscale atlas keeps one coverage byte per texel on the CPU
and uses R8 on GLES. Texture swizzles replicate red into green and blue.
LCD modes retain RGB8 and color emoji use their own atlas. A full 2048²
grayscale atlas now contains 4 MiB of pixel data per copy, down from
12 MiB. Actual allocation depends on populated rows and driver storage.

We compared release builds on Debian KVM, WSL2, llvmpipe, 1024×768.
The startup harness alternated builds with warm caches, a USB tablet,
`BCON_STARTUP_TIMING=1` and `--echo-delay-ms 0`. Excluding round zero,
the medians over 12 pairs were as follows.

| Measurement | RGB8 | R8 |
| --- | ---: | ---: |
| ASCII preload through atlas creation (µs) | 670.5 | 436.0 |
| First visible marker (ms) | 113.65 | 112.70 |
| First key to visible echo (ms) | 14.45 | 14.43 |
| RSS after echo (KiB) | 118,210 | 117,600 |

RSS fell in every pair. First visibility improved in six pairs and echo
in seven. Neither shows a consistent end-to-end speedup. In a separate
eight-pair memory check we appended 32 rows of 40 consecutive characters
starting at U+4E00 to the worker's ready string, positioning each row at
column 1 of lines 2–33. Median RSS fell from 129,818 to 125,718 KiB
with lower RSS in all eight pairs. The saved frames matched pixel for
pixel for both fixtures.

One bcon-only comparison measured key, typing and click medians of
11.73/13.24/14.21 ms before and 11.87/13.38/13.29 ms after. Listing
took 56.38/56.51 ms and the 10,000-line burst took 18.39/17.46 ms.
RSS after mixed output rose from 154,940 to 157,328 KiB in that run.
Repeating only mixed output three times per process in reverse then
forward order gave final RSS of 150,200 and 150,456 KiB for RGB8 and
150,768 and 150,028 KiB for R8. There was no consistent saving for
this workload.

The surfaceless test compared partial uploads with full restores on
llvmpipe and WSL D3D12 (RTX 4070 Ti). It also checked that grayscale
text on black produced equal red, green and blue values.

## Yazi previews and Kitty placement

On December 17, 2026, Debian KVM on WSL2 ran the release build on
llvmpipe at 1920×1080. Yazi 26.9.1 browsed 41 JPEGs (1920×1080 noise
with unique color markers). We injected 40 key presses per pass, sampled
the 600×338 preview via QMP, then checked the final selection. Counts
are distinct requested markers observed during each pass. Sampling can
miss brief frames. The 20 and 30 Hz passes revisited a warmed directory.
Some runs overlapped other tests, so treat these as exploratory results.

| Driver and Yazi delay | 10 Hz | 20 Hz | 30 Hz |
| --- | ---: | ---: | ---: |
| Automatic Sixel, 30 ms | 40 | 12 | 4 |
| Sixel, 0 ms | 40 | 31 | 17 |
| Unicode Kitty, 30 ms | 40 | 34 | 10 |
| Unicode Kitty, 0 ms | 40 | 40 | 38 |

All four reached the final image. At 10 Hz the median sampled blank
interval fell from 48 ms with default Sixel to 31 ms with Unicode Kitty
and no delay. Blank frames still occur. The application can erase the
old preview before sending the next one. Retaining deleted pixels in the
terminal would risk showing the wrong file. The older Kitty driver with
individual placements showed 19/40 at 20 Hz in a separate zero-delay
trial. Only test VMs selected drivers via environment overrides.

The [Yazi Sixel encoder](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-adapter/src/drivers/sixel.rs#L78-L114)
can send a register selection per pixel. Avoid collecting a vector of
numeric fields for each one. A 600×338 synthetic stream with 130 flat
rows and per-pixel color changes in the rest took 4.07 → 2.61 ms
(median of 41 alternating optimized host decodes). Five thousand generated
inputs matched the previous decoder. Input-to-visible time at 10 Hz
remained around 80 ms with the default Yazi delay.

The [Unicode driver](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-adapter/src/drivers/kgp.rs#L352-L429)
omits cell counts. bcon previously shrank the image to one cell. Infer
the dimensions from the image and cell size and update them on resize.
A separate Fastfetch 2.40.4 check exposed an incorrect cursor report after
ordinary Kitty placements. Follow [kitty's cursor advance](https://github.com/kovidgoyal/kitty/blob/1676cad/kitty/graphics.c#L1746-L1751)
and [right-edge wrap](https://github.com/kovidgoyal/kitty/blob/1676cad/kitty/screen.c#L4448-L4456).
The automatic-width PNG logo now survives alongside the OS text.
Repeat with `tests/automation/qemu/test --only kitty fetch-kitty yazi sixel`.

## December 17, 2026 media memory and input under load

Compared with 89facd2 on WSL2, Debian x86-64 guests with KVM, Virtio
VGA and llvmpipe (LLVM 19.1.7). The following measurements concern the
terminal process. Browser, player, guest and host totals differ.

### Decoding and peak memory

Kitty format 100 now repairs broken PNG checksums in the owned input
buffer and releases it before converting the decoded image to RGBA.
Other formats accepted by the image reader also avoid the encoded copy.
The decoder still validates dimensions and limits allocations. Two fresh
guests per version displayed a deterministic 1920×1080 RGB PNG (seed 42,
uncompressed DEFLATE, 4096-byte base64 chunks). The middle 1700×900
pixels matched across all captures. Peak RSS from VmHWM was 148920 and
148868 KiB before, 141160 and 140396 KiB after, a mean reduction of
7.9 MiB. This deliberately large input measures temporary storage.
Highly compressed pages should save less.

Sixel now keeps opaque RGBA registers plus a transparent entry outside
the wrapping register range. Expand into four-byte pixels by row and
flatten the vector without a copy. The palette costs 1028 extra bytes
per active decoder. Register redefinition, transparent holes, scaling
and stride padding remain covered by tests. The table below is the
median of 11 paired runs of the existing bench_sixel_decode fixture,
each taking the median of nine decodes. The isolated module used
rustc -O on the WSL host with logging disabled. Times include parsing.

| Declared raster | Before ms | After ms | Reduction |
| --- | ---: | ---: | ---: |
| 640×360 | 1.230 | 1.135 | 7.7% |
| 1000×564 | 3.016 | 2.796 | 7.3% |
| 1920×1080 | 11.399 | 10.633 | 6.7% |

Without declared dimensions the 1080p median fell from 11.359 to
10.670 ms. A separate lookup table built at finish had a small further
advantage in one round but duplicated the palette on every decode.
A boxed fixed-size palette was slightly slower. A single large decode
can still exceed the PTY processing budget.

### Repeated applications

At 1024×768 an idle release guest showed 124196 KiB RSS, including
56792 KiB of LLVM and 13144 KiB of graphics libraries. A separate
instrumented build wrapped Rust's system allocator and sampled live
allocation sizes. At 1080p the shell had 1085 KiB live, casty about
8860 KiB and mpv about 17535 KiB with direct transfer or 17351 KiB
with shared memory. After exit these fell to 1135–1141 KiB. Keep the
bounded reusable video frame. Discarding it after five seconds of
inactivity saved about 8 MiB RSS in only one of four pauses. The first
resume in that trial took 189 ms versus 135 ms with reuse, including
QMP polling at a source frame rate of 12 fps.

Run `tests/automation/qemu/test media-soak --cycles 10` to check
video, still images and casty 1.5.0 in one session. A separate 20-cycle
instrumented baseline at 1024×768 retained 53 file descriptors.
After casty exited, live Rust storage went from 1291 KiB on cycle 1
to 1295 KiB on cycle 20. RSS rose from 128760 KiB to 150548 KiB,
then stayed at 150548 KiB from cycle 10 through cycle 20 and five
seconds of rest. Resident anonymous pages increased without comparable
growth in live allocations.

In the final uninstrumented release, all 62 samples across ten cycles
showed 53 descriptors. RSS rose from 124104 KiB idle to 130916 KiB
after cycle 4 and stayed there through the rest sample. Another trial
with the intermediate build reached 149728 KiB. These short runs show
variable memory retention and cannot exclude a slow leak.

### Response and presentation

The final back-to-back comparison used one fresh guest per binary
without concurrent guest tests. Run `tests/automation/qemu/compare --term bcon --only typing click preview kittyload play30 shm30 play60 cjkburst emojiburst unicode ime`.
Each latency case has 100 QMP input-to-visible-marker samples. Timing
includes polling and guest scheduling.

| Load | Before median / p95 ms | After median / p95 ms |
| --- | ---: | ---: |
| Typing during scroll | 13.68 / 19.83 | 13.78 / 20.10 |
| Clicking during scroll | 13.61 / 14.94 | 13.66 / 19.90 |
| Sixel at 30 Hz | 13.18 / 13.83 | 13.19 / 13.84 |
| Kitty at 60 Hz | 13.14 / 19.09 | 13.49 / 14.35 |

None exceeded 50 ms in that pair. In two earlier alternating pairs
including overlapping guest workloads and an intermediate build
before early release of encoded bytes, two events per version exceeded
50 ms out of 800. Click p95 ranged from 20.56 to 23.14 ms in those
runs. Tail latency varied in both directions. No consistent improvement
in input latency or reason to change input scheduling was established.

For 10000-line Japanese and emoji bursts, the final pair measured
18.76 → 20.07 ms and 23.99 → 24.06 ms respectively. Earlier pairs
varied from 17.96 to 21.02 ms and 19.94 to 25.89 ms. The full Unicode,
CJK burst, emoji burst and Mozc conversion screenshots matched pixel
for pixel. Inspection covered mixed Latin and Japanese alignment,
combining marks, a flag, heart and a joined emoji. A separate deterministic
comparison of 5000 Sixel inputs with varied palette indices, aspect ratios,
overwrites and transparent areas matched every dimension and RGBA byte.

Both builds presented 120/120 and 240/240 numbered frames with direct
mpv transfer in the final pair. One earlier baseline lost three frames
during concurrent tests. With stock mpv 0.40.0 and shared memory at
30 fps both builds still missed frames (113/120 and 112/120). The
[shared name race](#who-removes-the-shared-memory-name) remains relevant.
With `--mpv-shm-fix --only shm30 shm60 --require-playback` the final
build saw 120/120 and 240/240 with zero Kitty errors. This control changes
the player. No change to shared memory ownership or access rules ships
with this work.

### Browser and regression checks

For casty 1.5.0 a local page repainted a deterministic 1920×1080
noise canvas and alternated a solid 600×600 square on click. Timings
include a 20 ms button hold, Chrome, transfer, presentation and QMP
polling. Each guest used automatic transport followed by forced inline
PNG. Each entry below is the median of 12 clicks, in milliseconds.

| Transport | Before, first pair | After, first pair | After, reverse | Before, reverse |
| --- | ---: | ---: | ---: | ---: |
| Automatic | 159.05 | 147.20 | 158.30 | 158.85 |
| Inline | 197.15 | 196.25 | 195.95 | 195.25 |

All 96 clicks produced the expected change. The first automatic result
did not repeat in reverse order. Avoid claiming a browser speedup.

Rust passed 361 tests with 17 ignored, including two cached shaping
checks which also passed when run explicitly. Python passed 39 tests.
The initial implementation passed all 51 default guest cases. After
shortening the encoded buffer lifetime, the ten targeted guest cases,
console-media, media-soak and the ARM64 compile check passed. Repeat
on physical hardware and Parallels before drawing conclusions about
display timing, GPU memory or physical input latency.

## December 17, 2026 pointer response during scrolling

In 3abca08 any pending input bypassed PTY scroll batching. Moving an
independent hardware cursor repeatedly interrupted otherwise continuous
text output. Keep the existing scroll deadline for batches consisting
entirely of cursor motion when the hardware move succeeded. Buttons,
selection, mouse reporting, the notification panel, software cursors and
keyboard input keep the interactive path. The image pre-upload guard
still treats pointer motion as input. No change to event forwarding,
motion acceleration or the normal scroll deadline.

Run `tests/automation/qemu/test pointer-latency` to repeat the three
text workloads. The temporary release build records the age of the
last libinput sample at successful DRM cursor ioctl return and the
interval between such returns. All timestamps are guest monotonic.
This includes ioctl cost and is sensitive to logging, scheduling and
coalescing. Multiple samples can be handled by one update. Neither
metric measures physical scanout, user perception or rendered FPS.

Debian x86-64 KVM, Virtio VGA, 1024×768, software GL. Alternate the
baseline and candidate four times in one VM, restarting the login
between runs. Each run emits 3,000 relative uinput motions per workload
at a target of 1,000 Hz. The PTY writer repeats 104 ASCII characters
or 48 Japanese characters per line. The extra image run alternates
320×200 red and blue RGB images with the same Kitty ID at 30 Hz,
using base64 chunks of 4,096 bytes. Report medians of per-run values
except for the worst observed interval.

| Input load | Build | Updates / 3 s | p50 gap | p95 gap | p99 gap | Worst gap | p50 age | p99 age |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | Before | 3000.0 | 0.999 | 1.053 | 1.079 | 2.508 | 0.105 | 0.16 |
| Idle | After | 3000.0 | 1.002 | 1.056 | 1.086 | 4.698 | 0.106 | 0.166 |
| ASCII | Before | 692.5 | 4.208 | 5.309 | 5.998 | 8.806 | 0.403 | 1.318 |
| ASCII | After | 1574.5 | 0.964 | 5.377 | 6.348 | 8.083 | 0.136 | 1.344 |
| Japanese | Before | 374.5 | 7.655 | 9.744 | 10.835 | 12.685 | 0.728 | 1.385 |
| Japanese | After | 1007.0 | 0.972 | 9.706 | 10.966 | 60.347 | 0.129 | 1.375 |
| Kitty | Before | 2510.0 | 0.999 | 1.087 | 7.546 | 10.678 | 0.102 | 0.952 |
| Kitty | After | 2505.5 | 0.999 | 1.067 | 7.553 | 10.572 | 0.102 | 0.966 |

Gap and age are in milliseconds. The final candidate (9a02abd) completed
2.27× as many moves for ASCII and 2.69× for Japanese. The PTY producer
wrote 425,920 → 1,393,600 ASCII lines and 166,400 → 675,840 Japanese lines
per three seconds, counted in batches of 640. The image producer wrote
90 frames in both cases. Intermediate text can be batched, so the number
of lines written does not say how many individual rows were displayed.

The gain is in typical responsiveness. Long gaps remained. The ASCII
and Japanese p99 intervals increased by 0.35 and 0.13 ms respectively.
One Japanese run had a 60.347 ms gap. An earlier pilot with other VMs
active also had a 70.253 ms gap on the baseline. The cause is unknown.
The first prototype also allowed motion during image pre-upload. One
image run had a 21.751 ms gap. We kept the narrower text-only change
and ran the final comparison without other test VMs. These samples
cannot establish the cause of isolated stalls. Check physical pointer
motion, frame cadence and tail latency on real GPUs and Parallels.

## December 17, 2026 console history and search

Compared release test executables on x86-64 WSL2 (Ryzen 9 5950X).
Run `cargo test --locked --release --bin bcon bench_history_memory -- --ignored --nocapture`
at each revision. The fixture feeds 22,000 mixed styled rows into a
100×37 terminal with 20,000 history rows. It finds 20,036 occurrences of
`開発中`, closes search, then changes width to 20 columns. Each run starts
a new process. All six orders of the three executables ran four times each.
Times are medians with median absolute deviation across 24 runs per build.
RSS growth is the within-process difference immediately across search.

| Revision | Search, ms | RSS growth, KiB | Resize, ms |
|---|---:|---:|---:|
| `983c19e` | 7.555 ± 0.193 | 3,924 | 65.041 ± 0.258 |
| `8c546b4` with logical search and passive reflow marks | 4.259 ± 0.028 | 832 | 65.936 ± 0.379 |
| `d3679d7` skipping earlier rows during mark lookup | 4.281 ± 0.035 | 832 | 65.320 ± 0.187 |

Storing ordered match endpoints and deriving highlights for visible rows
reduced median search time by 43% and incremental RSS by 79% on this fixture.
Skipping position lookup before the earliest tracked row recovered about
0.62 ms of resize time. The final median remained 0.28 ms above baseline.
This measures CPU-side history processing. It excludes visible highlight
rendering and re-running an open search on resize. See the
[console test record](console-plan.ja.md#results) for KVM observations.

## December 16, 2026 reusing direct buffers for short prompts

[Weston's GL renderer](https://github.com/wayland-mirror/weston/blob/main/libweston/renderer-gl/gl-renderer.c)
distinguishes damage accumulated since a particular buffer was last
drawn from the change since the previous presentation. bcon already
uses buffer age for retained copies and edits beside isolated previews.
This experiment applies the same rule to sparse text drawn directly
into the EGL back buffer. A short shell prompt used to clear the entire
surface for each keystroke. It already skipped the retained FBO copy.

### What changed

On an unrotated, single live pane with a hardware pointer, reuse the
back buffer when the cursor row is the only dirty row and matching
successful swaps cover the reported buffer age. Text-only and preview
histories have distinct keys. Failed image isolation, unknown age,
changes of scene, missing swaps and complex overlays prevent reuse.
The existing sparse path allows up to four occupied rows and excludes
color symbols. Text-only reuse clears a full-width three-row band,
including a guard row on either side, and draws the sparse scene under
the same scissor. This preserves adjacent ink and still shapes whole
lines. The preview path keeps its single-row clip. No extra framebuffer,
thread, user setting or synchronization is needed.

At 1024×768 with 20 px cells, an interior edit clears 61,440 pixels
instead of 786,432. This is geometric coverage. It does not measure
memory traffic or guarantee that the display driver transfers fewer
pixels. The first edits still initialize the back buffers normally.

### Alternating release results

Baseline `99cf67e81c1b` and candidate `07a5256ccaa8` (SHA-256
prefixes). WSL2 x86-64 QEMU/KVM, four vCPUs, Debian with Mesa 25.0.7,
1024×768, USB tablet. Each backend ran ABBA in a single VM with
60 keys per case per launch, 45 ms apart. The table pools 116–120
recorded guest key-to-flip samples per cell in ms. A few early keys
had no timing sample. All workers consumed all keys. Images at the
end of each case matched the baseline on that backend.

| Backend | Workload | p50 before → after | p95 before → after | Swap p50 before → after |
| --- | --- | ---: | ---: | ---: |
| llvmpipe | Prompt | 2.47 → 1.45 | 4.92 → 3.63 | 1.37 → 0.30 |
| llvmpipe | Styled Japanese prompt | 2.59 → 1.52 | 3.15 → 3.24 | 1.41 → 0.38 |
| llvmpipe | Dense edit | 1.69 → 1.70 | 3.64 → 3.04 | 0.26 → 0.27 |
| virgl D3D12 | Prompt | 11.77 → 11.73 | 14.17 → 13.75 | 0.10 → 0.09 |
| virgl D3D12 | Styled Japanese prompt | 11.71 → 11.72 | 13.23 → 12.95 | 0.10 → 0.10 |
| virgl D3D12 | Dense edit | 11.91 → 11.75 | 15.13 → 14.12 | 0.10 → 0.09 |

Software prompt medians fell by about 41%. The styled prompt p95 rose
0.09 ms in this run. The dense path and virgl show no clear benefit.
The [rows runner](../tests/automation/qemu/rows.py) now includes both
prompt workloads with 80 keys each. The `row-damage` regression changes
from dense to sparse text, shortens a colored Japanese line and compares
the result with a full redraw. A negative control clearing the band
while redrawing only its middle row failed this comparison.

A separate run of all ten rows cases with 80 keys per case matched
every final capture between release builds. The plain and styled prompt
medians were 2.44 → 1.37 and 2.55 → 1.48 ms. One- and four-line scrolls
measured 3.48 → 3.49 and 4.95 → 5.05 ms. RSS ended at 146428 → 154720
KiB in these two VMs. The difference appeared earlier during the
overlapping image test, where sparse text reuse is disabled. It did
not recur consistently in the isolated 4K prompt measurements below.

### 3840×2160

The same two binaries ran ABBA again with 40 keys at 85 ms intervals
in each prompt case. Guest display logs and captured image dimensions
confirmed 3840×2160. Each cell pools 79–80 timings. Each CPU and RSS
median has only two observations per build. CPU covers the terminal
process for 40 keys, summed across threads in 10 ms ticks. RSS was
sampled after the last key. Both exclude host rendering and the PTY
worker.

| Backend | Prompt | p50 ms before → after | p95 ms | CPU ms | RSS KiB |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | Plain | 14.86 → 1.98 | 17.84 → 15.02 | 2050 → 255 | 122896 → 121540 |
| llvmpipe | Styled | 14.99 → 2.19 | 16.66 → 14.62 | 2045 → 265 | 122960 → 122862 |
| virgl D3D12 | Plain | 12.81 → 12.55 | 21.36 → 20.76 | 140 → 90 | 92002 → 91334 |
| virgl D3D12 | Styled | 12.82 → 12.71 | 14.24 → 14.33 | 75 → 75 | 92208 → 92558 |

Final captures matched for both prompts on each backend. In software
the plain prompt's median swap interval fell from 12.52 to 0.65 ms.
The first frames still pay for full clears, which affects the tail
of these short sequences. On virgl the swap median stayed at 0.13 ms.
No physical GPU or input-to-photon result is implied. Repeat the
[4K prompt cases](../tests/automation/README.md) on hardware with
different buffer ages and check line transitions, scrolling and IME.

A separate check of `rows --prompts-4k` in fresh software VMs
reproduced the plain prompt median (14.65 → 2.05 ms). Its p95 rose
from 17.92 to 22.75 ms. The first two recorded candidate intervals
were 124.89 and 22.75 ms, including 19.17 and 20.85 ms in rendering.
Of 40 keys, each build recorded 39 samples. After the first five
samples the largest candidate interval was 4.58 ms. The styled case
measured 14.79 → 2.20 ms at p50 and 15.51 → 14.94 ms at p95.
Do not assume that every key in a fresh session benefits.

### Other workloads

One warm VM per build and backend with the desktop comparison worker
at 1024×768. Software ran baseline then candidate, virgl the reverse.
The single calibration key and 100 host key echoes measure a different
endpoint from guest key-to-flip time. All scroll results matched a full
redraw. All four runs captured 120/120 playback counters at 30 fps.

| Check | llvmpipe before → after | virgl before → after |
| --- | ---: | ---: |
| Calibration key ms | 13.21 → 12.28 | 37.66 → 41.08 |
| Host echo p50 ms | 12.19 → 11.91 | 18.88 → 18.89 |
| Host echo p95 ms | 13.65 → 13.01 | 20.66 → 21.45 |
| Scroll markers seen out of 120 | 120 → 120 | 119 → 120 |
| Burst ms | 17.86 → 18.24 | 23.92 → 22.85 |
| Flood median ms to cursor report | 2.31 → 2.43 | 2.63 → 2.63 |
| RSS after flood KiB | 146444 → 146780 | 96580 → 96076 |

These are regression checks with too few launches to resolve small
differences. In particular, the slower single virgl calibration key
precedes the streak of edits needed for reuse. There is no evidence
of a general first-key or playback improvement.

Repeating the virgl input and scroll controls in reverse order
gave calibration 35.46 → 35.70 ms and echo p50 / p95 of 18.80 / 21.44
→ 18.95 / 20.76 ms. The p95 difference changed sign. Scroll captures
again showed 119 → 120 markers and matched the full redraw.

### Which compositor techniques apply here

- [EGL_KHR_partial_update](https://registry.khronos.org/EGL/extensions/KHR/EGL_KHR_partial_update.txt)
  describes the target buffer before drawing. [Swap with damage](https://registry.khronos.org/EGL/extensions/KHR/EGL_KHR_swap_buffers_with_damage.txt)
  describes changes to the surface at presentation. Both guest GBM
  displays advertised EGL_EXT_buffer_age. Neither advertised partial
  update or KHR/EXT swap with damage. Keep using GLES scissoring on
  these drivers. Before trying either extension on hardware, account
  for the cursor and every overlay drawn after the text pass.
- [Weston's DRM backend](https://github.com/wayland-mirror/weston/blob/main/libweston/backend-drm/drm-gbm.c)
  maps render buffers to DRM framebuffers. The bcon probe saw AR24
  GBM buffers with an implicit (Invalid) modifier on llvmpipe and
  Linear on virgl. Both advertised EGL DMA-BUF import modifiers, but
  DRM_CAP_ADDFB2_MODIFIERS was zero and the primary plane lacked
  IN_FORMATS on both. Explicit [layout negotiation](https://docs.kernel.org/userspace-api/dma-buf-alloc-exchange.html)
  needs testing on a device offering a common format and modifier.
  The direct prompt path already avoids an intermediate texture.
- [fbcon panning](https://github.com/torvalds/linux/blob/master/drivers/video/fbdev/core/fbcon.c)
  inspired a disposable primary-plane test. A 1024×1536 XRGB dumb
  buffer with three colored bands supplied a 1024×768 view. Both
  virtio devices accepted TEST_ONLY and blocking commits for SRC_Y
  offsets of 0, 20 and 768 pixels. A 2D capture confirmed that 20 px
  of red disappeared at the top and blue appeared at the bottom.
  No scrolling speedup follows from this static test. Live scrolling
  would need safe writes outside scanout, a wrap strategy, fixed UI
  handling and more memory. Keep the existing scroll cache.
- [KWin commit merging](https://github.com/KDE/kwin/blob/master/src/backends/drm/drm_commit_thread.cpp)
  needs independent pending work. Both virtual devices lacked an
  overlay plane. bcon already skips terminal rendering on eligible
  video-only updates. [Mutter's frame clock](https://github.com/GNOME/mutter/blob/main/clutter/clutter/clutter-frame-clock.c)
  tracks outstanding presentations. Before introducing a deeper queue,
  measure missed refreshes and input latency on a physical panel under
  mixed video and text load. No scheduling changes were made here.

## December 16, 2026 tracing the virgl first commit

The earlier `initial_commit_start` → `modeset` interval spans the
whole switch, including validation and plane discovery. Release
`e4e0c19`, KVM, Debian, virgl over WSL2 D3D12 on the RTX 4070 Ti,
warm guest caches. Both seats displayed the same PTY test workload.
The following medians are in ms. The USB and virtio columns refer
to the tablet, with the same virtio-vga-gl adapter in both VMs.

### Guest and host traces

We filtered the guest function graph to the DRM atomic, fence and
cursor paths and timed host virglrenderer calls and SDL swaps in
the QEMU process. Each column pools eight launches after priming,
four with capture and four without. The guest trace separates test
and commit by ioctl order. The host trace uses the last command
submission preceding the frame fence. Host and guest work overlaps,
so the two groups of rows cannot be added.

| Guest interval | USB | virtio |
| --- | ---: | ---: |
| Full switch | 38.980 | 58.934 |
| First atomic ioctl (test) | 0.015 | 0.015 |
| DMA fence wait inside second ioctl | 38.729 | 58.664 |
| Full switch less fence wait, per sample | 0.272 | 0.268 |

The stack was `drm_mode_atomic_ioctl` → `drm_atomic_helper_wait_for_fences`
→ `dma_fence_wait_timeout` → `dma_fence_default_wait`. Waiting for
the rendered buffer accounts for over 99% of the switch in both VMs.
Skipping validation would save very little and removing synchronization
could expose an unfinished frame.

| Host interval | USB | virtio |
| --- | ---: | ---: |
| Final virgl_renderer_submit_cmd | 3.75 | 22.91 |
| Following virgl_renderer_create_fence | 24.93 | 24.64 |
| Return from that call to SDL swap hook entry | 9.77 | 10.03 |

With USB, renderer construction on the surfaceless worker allowed
a separate earlier submission. With fast input the main thread built
the renderers and sent more commands with the frame. The final host
submission took about 19 ms longer. Time inside a host API call
includes any driver work or blocking there. It cannot establish GPU
execution time or prove that shader compilation was responsible.

### Host renderer control

Keep virgl and USB in the guest. Run QEMU once with the WSL D3D12
host renderer and once with host llvmpipe, checking both renderer
strings. This differs from running llvmpipe inside the guest. Each
VM ran ten warm launches, five with capture and five bypassed, with
host call tracing including virgl_renderer_poll. Guest kernel tracing
was off. The table shows medians in ms across separate VMs.

| Interval | D3D12 | Host llvmpipe |
| --- | ---: | ---: |
| Guest full switch [min, max] | 38.48 [37.47, 39.90] | 14.40 [13.78, 14.90] |
| Host final command submission | 3.84 | 4.09 |
| Host fence creation call | 24.46 | 0.50 |
| Fence call return to SDL swap hook | 9.67 | 10.93 |
| Last poll entry to SDL swap hook | 0.36 | 1.55 |

The 24.08 ms difference in the switch closely tracks the 23.96 ms
difference in the host fence call. This localizes much of the wait to
the host rendering path on WSL. The remaining interval includes host
polling. These measurements cannot distinguish GPU completion from
notification latency. They also do not compare sustained rendering
performance or justify forcing software rendering.

### Capture overhead

The virgl runner reads the SDL hook's saved PPM. Pausing the Python
poller alone leaves GL readback active. In a separate control we
alternated capture enabled and bypassed inside the swap hook while
still calling SDL. We waited 320 ms before enabling capture again
and verified the key echo on the next frame. The bypassed interval
has no host marker measurement. These guest timings include ten
warm pairs per seat, tracing on, without kernel function tracing.

| Guest interval | USB capture → bypass | virtio capture → bypass |
| --- | ---: | ---: |
| Full switch | 38.13 → 38.28 | 58.30 → 58.60 |
| Switch return to retirement | 18.33 → 13.95 | 18.18 → 13.86 |

Readback affected work after the switch. It did not account for
the long fence wait.

### Scheduling trials

Twelve warm rounds per seat, rotating the four launch positions
and reversing order in blocks. Tracing on, normal host capture and
immediate echo. One experimental release used temporary switches
for the variants. Wins compare against the merged build in the
same round. CPU is guest process time, sampled in 10 ms ticks.

| Tablet | Trial | Host marker ms [Q1, Q3] | Wins | Switch ms | CPU ms |
| --- | --- | ---: | ---: | ---: | ---: |
| USB | Baseline | 145.22 [142.99, 146.18] | — | 38.93 | 80 |
| USB | Flush before renderer setup | 145.09 [142.70, 146.95] | 9/12 | 39.28 | 100 |
| USB | Flush after text renderer setup | 144.18 [142.22, 146.05] | 7/12 | 39.56 | 100 |
| USB | Finish after swap | 146.25 [143.62, 149.32] | 2/12 | 0.24 | 140 |
| virtio | Baseline | 145.02 [143.99, 146.99] | — | 59.42 | 90 |
| virtio | Flush before renderer setup | 140.09 [138.14, 142.81] | 11/12 | 40.15 | 100 |
| virtio | Flush after text renderer setup | 146.20 [145.15, 147.46] | 5/12 | 39.64 | 110 |
| virtio | Always prepare surfaceless when supported | 139.30 [136.40, 140.12] | 11/12 | 40.39 | 100 |

The explicit finish moved 39.03 ms into swap return to buffer lock.
Forcing worker setup with fast input saved 5.72 ms (3.94%) at the
cost of an extra context handoff and higher median CPU. USB already
takes this path. The flush variants increased CPU and the benefit
depended on the seat. We removed all four variants and retained
only the [timing markers](../tests/automation/README.md#alternating-startup-samples).

### Checking the new markers

Release `99cf67e81c1b` against `1e04efa133b4` with tracing enabled,
ten alternating warm pairs and immediate key echo. Priming images
matched pixel for pixel in all three VMs. Each new trace contained
the atomic and cursor intervals in order. Medians in ms.

| Backend and tablet | Test | Commit | Cursor install | Cursor move | Host marker before → after |
| --- | ---: | ---: | ---: | ---: | ---: |
| virgl USB | 0.014 | 39.651 | 16.386 | 1.810 | 143.69 → 145.36 |
| virgl virtio | 0.015 | 60.169 | 16.330 | 1.815 | 145.81 → 146.41 |
| llvmpipe USB | 0.014 | 0.079 | 4.128 | 0.073 | 113.44 → 108.30 |

The instrumented build won 5, 4 and 6 pairs respectively. Treat
these as checks of the measurement path. No runtime optimization
is inferred. On physical Linux and Parallels compare the blocking
ioctl interval and the time to actual prompt display before considering
changes to synchronization. The host virgl timings are specific to this
VM stack. Cursor installation happens after committing the first image
and can affect immediate input even if the image is already visible.

## December 16, 2026 checking the 100 ms target after PR #65

Release `e4e0c19` (SHA-256 prefix `1e04efa1`), WSL2 x86-64, QEMU/KVM,
Debian guest with Mesa 25.0.7. We ran the same binary in both slots of
the alternating runner, pooling ten warm pairs after priming per VM.
Each launch sent a key immediately after marker detection. USB is the
usual QEMU tablet. The virtio tablet is a device control in another VM.
Both seats retain keyboard and pointer input. Virgl uses host D3D12
on the RTX 4070 Ti. Neither backend measures a physical display.

### Two clocks

These traces use the launcher's guest stamp just before exec through
first-frame retirement, and independently the host trigger through
marker detection. All 80 measured traces processed a PTY change by
the start of the first draw. Each interval is computed per launch
before taking medians [inclusive quartiles] in ms. The two intervals
overlap. Host observation can precede completion of cursor setup.

| Backend | Tablet | Guest exec to PTY frame | <100 ms | Host marker | <100 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | USB | 95.53 [91.18, 96.13] | 20/20 | 108.58 [106.70, 114.56] | 0/20 |
| llvmpipe | virtio | 69.91 [66.21, 70.66] | 20/20 | 88.55 [80.85, 89.43] | 20/20 |
| virgl | USB | 145.70 [144.12, 146.81] | 0/20 | 145.64 [143.40, 150.21] | 0/20 |
| virgl | virtio | 146.01 [143.23, 147.79] | 0/20 | 147.48 [143.92, 148.85] | 0/20 |

Input, GPU worker completion, first draw and modeset return below are
cumulative from main. Only the blocking commit column is a duration.
The GPU worker includes renderer setup when input is still pending.

| Backend | Tablet | Input | GPU worker | Draw start | Blocking commit | Modeset return |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| llvmpipe | USB | 75.86 | 54.16 | 79.27 | 0.20 | 86.68 |
| llvmpipe | virtio | 20.39 | 42.48 | 56.21 | 0.23 | 64.37 |
| virgl | USB | 77.86 | 52.57 | 82.60 | 40.55 | 123.83 |
| virgl | virtio | 21.41 | 33.19 | 62.19 | 60.92 | 124.46 |

The USB tablet alone took 55–56 ms to open. The keyboard opened
after it, so deferring input setup risks losing early keys. XKB through
input completion cost about 2 ms. With faster input, driver work becomes
critical. On virgl the 20 ms earlier draw coincided with a 20 ms longer
blocking commit. Moving input earlier alone would miss the target here.

To check the cost of host image polling, a temporary runner
alternated normal polling with a 250 ms pause before the first
post-launch screenshot (ten warm virgl pairs per tablet, tracing on,
no echo). Only guest intervals are comparable. Median blocking commit
fell from 40.28 to 39.17 ms on USB and 61.14 to 59.81 ms on virtio.
Guest exec to PTY frame fell from 145.39 to 142.52 ms and 145.38 to
140.83 ms respectively. On virgl the Python poller reads an image
written by the SDL hook. The hook still performed GL readback during
the pause. The separate bypass experiment above isolates that cost.

With tracing disabled in four more VMs, only the virtio tablet with
llvmpipe consistently cleared 100 ms on the host. CPU excludes the
PTY worker and has 10 ms resolution. All major fault medians were zero.

| Backend | Tablet | Host marker ms | <100 ms | Echo ms | CPU ms | RSS KiB | Minor faults |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| llvmpipe | USB | 113.62 [108.68, 115.45] | 0/20 | 14.72 | 95 | 118024 | 16726 |
| llvmpipe | virtio | 85.54 [80.95, 89.55] | 20/20 | 14.77 | 90 | 117904 | 16455 |
| virgl | USB | 143.40 [142.63, 147.60] | 0/20 | 31.86 | 80 | 90646 | 8297.5 |
| virgl | virtio | 145.24 [142.78, 150.80] | 0/20 | 31.18 | 85 | 90918 | 7827 |

To repeat, use the same release binary twice. Run with and without
`--virgl`, with and without `--virtio-tablet`, then unset
`BCON_STARTUP_TIMING` and repeat.

```sh
BCON_STARTUP_TIMING=1 python3 tests/automation/qemu/startup.py \
    target/release/bcon target/release/bcon --repeat 10 --echo-delay-ms 0
```

### Changes tested and removed

The following release trials compare each prototype with the merged
binary, alternating AB/BA. Times are warm host marker medians in ms
except the fresh shader row. Each GPU cell shows before → after and
paired wins. A dash indicates no run.

| Prototype | llvmpipe | virgl |
| --- | ---: | ---: |
| Bind window on GPU worker, traced | 114.70 → 113.55 (8/10) | — |
| Also draw one scratch glyph before handoff | 110.67 → 104.51 (9/10) | 143.84 → 148.17 (2/10) |
| Scratch glyph in separate FBO | 114.64 → 105.53 (13/15) | 143.88 → 140.77 (8/10) |
| Same FBO with fresh guest shader cache | 179.95 → 181.14 (4/10) | — |
| FBO with zero viewport | 107.40 → 106.69 (5/10, traced) | 147.53 → 143.95 (8/10) |
| Parallel main font read, explicit file | 107.91 → 108.19 (4/10) | 153.07 → 148.24 (7/10) |
| Parallel system font lookup, traced | 115.22 → 113.98 (8/10) | — |

Moving the window complicated ownership for a small effect. A trial
draw could hide about 5 ms of first text work on llvmpipe, but virgl
CPU rose from 80 to 120 ms with the window and to 105 ms with the
separate framebuffer. The latter also raised llvmpipe RSS by 284 KiB
and CPU from 90 to 100 ms. Treat the two llvmpipe separate FBO runs
as exploratory because a single-core host build overlapped them.
Even with a zero viewport virgl used 110 ms of CPU. Parallel font
lookup moved input startup from 9.12 to 5.85 ms with a system family,
with little effect on the marker and no consistent gain across fonts.

No runtime change survived these checks. On physical Linux repeat with
the actual seat and a real prompt, record device open and KMS timings
and compare against external display observation. On ARM64 Parallels
record the virtual input devices and renderer first, then repeat warm
and cold launches and immediate key echo. Neither host has been tested
in this series.

## December 16, 2026 first content modeset

The first composed GBM buffer can also carry the initial blocking KMS
commit. With the desktop comparison worker this removed one clear,
swap, front buffer lock and display transaction. A normal launch still
renders immediately, even if the shell has yet to produce text. We do
not wait for a prompt. The benchmark stops when the host sees the PTY
marker's green strip. The saved images also show the worker's text.

### What Mesa already does

[Zink's startup investigation](https://www.supergoodcode.com/startup/)
covered warm GTK on Intel via OpenGL over Vulkan. It moved shader work
off a blocking path and timed up to SwapBuffers. The
[Mesa 24.2 release notes](https://docs.mesa3d.org/relnotes/24.2.0.html)
list threaded Zink graphics shader initialization and program setup.
They also list llvmpipe ORCJIT shader caching. More recently
[Mesa 26.2](https://docs.mesa3d.org/relnotes/26.2.0.html) moved llvmpipe
shader caches and LLVMContext to the screen. These are driver changes.
Neither guest used Zink, and both ran Mesa 25.0.7. There is no evidence
here of faster shared library loading from these changes.

bcon already overlaps renderer construction with input when possible.
For this experiment we left shaders, cache settings and threading alone
and checked whether the application needed two buffer presentations.
The [Mesa cache controls](https://docs.mesa3d.org/envvars.html#envvar-MESA_SHADER_CACHE_DIR)
allow a fresh cache directory per launch. This isolates the guest cache
from the host's graphics stack, whose caches remain uncontrolled.

### Incremental results

Release SHA-256 prefixes `176ea73d` → `0a800ff9` on the WSL2 KVM setup
below. The baseline already overlaps EGL and renderer setup with input.
Each row uses the [alternating runner](../tests/automation/README.md#alternating-startup-samples)
with ten measured pairs after priming, normal USB input and startup
tracing off. Times are host-observed ms, median [inclusive quartiles].
Warm keeps both guest caches. Shader changes only the guest Mesa
directory. Cold also drops clean guest pages. Virgl includes D3D12 on
the RTX 4070 Ti and host readback. No run measures physical scanout.

| Guest | Cache | Before | After | Reduction | Wins |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | warm | 121.27 [119.25, 123.09] | 112.79 [106.16, 113.23] | 7.00% | 10/10 |
| llvmpipe | shader | 179.18 [177.21, 180.31] | 172.61 [171.30, 174.25] | 3.67% | 9/10 |
| llvmpipe | cold | 472.20 [469.43, 477.93] | 465.25 [462.90, 470.52] | 1.47% | 8/10 |
| virgl | warm | 178.52 [175.18, 181.11] | 144.64 [142.57, 155.17] | 18.98% | 9/10 |
| virgl | shader | 186.06 [184.28, 191.25] | 155.57 [152.57, 158.20] | 16.39% | 10/10 |
| virgl | cold | 345.92 [341.06, 348.77] | 310.54 [306.76, 317.72] | 10.23% | 10/10 |

Process medians from the guest 150 ms after detection. CPU has 10 ms
resolution and excludes the child. RSS excludes host graphics memory.

| Guest | Cache | CPU ms before → after | RSS KiB | Minor faults | Major faults |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | warm | 90 → 80 | 117954 → 117962 | 16276 → 13930.5 | 0 → 0 |
| llvmpipe | shader | 180 → 170 | 126592 → 126604 | 18033 → 15521.5 | 6 → 6 |
| llvmpipe | cold | 250 → 240 | 125518 → 125350 | 17518.5 → 15068 | 740 → 745 |
| virgl | warm | 80 → 80 | 90716 → 90666 | 8298 → 8298.5 | 0 → 0 |
| virgl | shader | 100 → 90 | 92392 → 92314 | 8587 → 8561 | 6 → 6 |
| virgl | cold | 140 → 140 | 91532 → 91452 | 8289.5 → 8284 | 608 → 613 |

### Where the time went

With tracing on in separate warm guests, marker times were
118.99 → 113.14 ms (8/10 wins) and 173.53 → 143.22 ms (10/10).
Every measured trace processed a PTY change before the first draw.
In all 20 new traces the first rendered buffer went through the
blocking switch with no earlier swap or later flip for that frame.

| Median guest ms | llvmpipe | virgl |
| --- | ---: | ---: |
| Old neutral clear through modeset | 1.84 | 11.13 |
| Main to first draw, before → after | 85.17 → 82.16 | 108.32 → 81.07 |
| Old submit to flip retirement | 0.09 | 39.45 |
| New blocking switch | 0.27 | 39.33 |
| New switch return to submission marker | 2.70 | 18.32 |
| Main to retirement, before → after | 95.69 → 92.47 | 151.12 → 139.20 |

Virgl still spent about 39 ms committing content. The gain came from
starting that work earlier. In the new path `modeset` marks the return
from the blocking switch. The cursor plane is installed after that
commit because the switch can disable it. The `submitted` and `retired`
markers include this setup, which can overlap host observation. Guest
and host clocks have different starting points. Do not sum the rows.

### Compatibility checks

Only an active, unprivileged launch with an early PTY and without
`--safe-mode` takes this path. Login and safe mode retain the neutral
modeset. The first frame goes through the normal synchronized update
and VT focus checks. A rejected first commit requests safe recovery
and relayout immediately. The saved CRTC is kept only after a successful
switch. A successful recovery or resume supersedes the pending commit.

Separate guest diagnostics with `MESA_SHADER_CACHE_SHOW_STATS=true`
confirmed llvmpipe had 0 hits and 11 misses with an empty cache and
11 hits and 0 misses on relaunch. Virgl reported 0/5 then 5/0. These
are guest lookups only. No precompiled cache or Mesa setting ships.
A fresh guest shader cache still cost roughly 60 ms on llvmpipe across
the new warm and shader rows. The cold llvmpipe change is small relative
to the observed spread. Driver loading remains an open problem.

The four warm regression guests used the original comparison workload
with tracing on, AB for llvmpipe and BA for virgl. Key timings use
100 echoes per run. The calibration key is sent after the alphabet
appears. First scroll is the time to counter 1. Timing units are ms.

| Guest | Calibration | Key median | Key p95 | First scroll | Updates / 120 |
| --- | ---: | ---: | ---: | ---: | ---: |
| llvmpipe | 13.32 → 12.33 | 12.09 → 12.07 | 12.98 → 12.94 | 27.86 → 27.77 | 120 → 120 |
| virgl | 38.68 → 27.02 | 18.82 → 19.09 | 20.31 → 20.71 | 53.92 → 55.44 | 119 → 119 |

The virgl key median rose 0.27 ms and first scroll rose 1.52 ms in
this single pair. These runs cannot rule out a small regression.
Every scroll end frame matched a full redraw. All four 30 fps checks
captured 120/120 counters without reported mpv drops. All 23 saved
RGB frames per backend matched, including Japanese, emoji, IME,
geometry, Kitty and Sixel. The eight priming image pairs also matched.

In a disposable debug build one injected error failed the first atomic
modeset just before the test-only commit. Both drivers logged recovery
with safe settings and showed the PTY marker. Both traces included a
subsequent flip and were excluded from benchmarks. A separate guest
wrapper made the cursor ioctl fail. Both release runs logged software
fallback and displayed the marker. Explicit safe mode retained the
initial neutral swap on both drivers. None of these test hooks ships.

Rust passed 326 tests with 14 ignored. All 34 QEMU Python tests passed,
including traced frame order, as did the default 50 guest scenarios
and 1,529 Unicode width checks. The display suite passed all 18 checks,
including login without a monitor, two outputs, rollback, reconnect,
VT, input, geometry and mouse tests across four rotations. The AArch64
GNU cross-check passed without ARM execution. On physical Linux and
Parallels recheck the initial buffer, cursor plane, unsupported mode
fallback, return to the previous VT and actual prompt and key latency.

### Immediate input tradeoff

A separate raw PTY test injected x as soon as the marker appeared or
50 ms later and waited for the worker to change the strip and echo x.
These are medians in ms for ten alternating release pairs per row,
tracing off. The harness now exposes this diagnostic as `--echo-delay-ms`.
The final option and ordinary mode were smoke tested separately.

| Backend | Cache | Delay | Key to visible echo | Launch to visible echo |
| --- | --- | ---: | ---: | ---: |
| llvmpipe | warm | 0 | 13.79 → 14.95 | 134.15 → 128.17 |
| llvmpipe | warm | 50 | 14.49 → 15.04 | 184.44 → 178.04 |
| llvmpipe | shader | 0 | 14.38 → 14.99 | 195.00 → 185.96 |
| virgl | warm | 0 | 21.07 → 31.12 | 195.36 → 179.20 |
| virgl | warm | 50 | 22.21 → 22.07 | 248.30 → 217.46 |
| virgl | shader | 0 | 20.77 → 31.05 | 207.90 → 185.42 |

Immediate warm key-to-echo latency increased in all ten pairs on
each backend. The launch-to-echo median still fell in all conditions.
On virgl the extra delay disappeared after 50 ms. In a separate guest
strace a cursor install ioctl took 12.16 ms after the commit. This is
consistent with input queuing while the new screen is already visible.
The first standalone launches in fresh VMs can be much slower and are
excluded from these relaunch statistics.

Two alternatives were rejected. Installing the cursor before the commit
risks losing the cursor plane when KMS resets it. Querying EGL back
buffer age before the commit improved the immediate key median by
0.90 ms on llvmpipe and 2.11 ms on virgl in a separate trial. It left
the larger virgl delay and won only 4/10 and 7/10 marker comparisons
respectively. Avoid depending on allocation side effects of a query.

## December 16, 2026 follow-up on input and renderer startup

This comparison covers all startup changes from `4a67a40` to the
current release build, with tracing off. The endpoint is the first
host capture showing the PTY worker's green marker alongside its text.
It includes host polling and display readback. The worker replaces the
interactive shell. These KVM guests on WSL2 use the standard USB tablet,
llvmpipe or virgl over D3D12 on an RTX 4070 Ti. They do not measure
physical scanout. Each row uses ten alternating pairs after priming,
with median times in ms [inclusive quartiles]. Cold drops guest clean
pages and uses a fresh guest Mesa directory. Warm retains both.

| Backend | Cache | Original | Current | Reduction | Wins |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | warm | 137.96 [131.23, 139.68] | 119.69 [116.53, 123.60] | 13.24% | 10/10 |
| virgl | warm | 206.09 [203.75, 210.94] | 174.51 [171.47, 176.15] | 15.32% | 10/10 |
| llvmpipe | cold | 473.69 [465.67, 483.76] | 471.59 [470.09, 475.20] | 0.44% | 6/10 |
| virgl | cold | 344.47 [341.76, 356.54] | 341.70 [340.98, 345.64] | 0.80% | 6/10 |

Both backends improved on every warm pair. Cold differences are
small relative to the spread, with only six wins each. In particular,
the warm result still exceeds 100 ms on the default devices. Guest
page faults and driver loading remain important for cold starts.
The four pairs of saved initial frames matched pixel for pixel.

Process medians sampled about 150 ms after marker detection. CPU
resolution is 10 ms and excludes the child. RSS excludes host GPU memory.

| Backend | Cache | CPU ms before → after | RSS KiB | Minor faults | Major faults |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | warm | 85 → 95 | 118222 → 118014 | 16567 → 16548 | 0 → 0 |
| llvmpipe | cold | 250 → 250 | 125538 → 125552 | 17520.5 → 17974.5 | 741 → 740 |
| virgl | warm | 70 → 80 | 90866 → 90708 | 8328.5 → 8298 | 0 → 0 |
| virgl | cold | 140 → 140 | 91544 → 91662 | 8274 → 7797 | 609 → 608 |

### Why the input thread was busy

The [alternating runner](../tests/automation/README.md#alternating-startup-samples)
records the guest input inventory. On this seat, event3 was QEMU's USB
tablet. In a separate ten-launch warm llvmpipe diagnostic, creating the
libinput context took 0.018 ms and assigning the seat took 68.535 ms.
The tablet open alone took 56.565 ms. The keyboard, two virtual pointers
and power button each took 0.52–0.60 ms. These medians came from a
temporary guest wrapper. The built-in trace now times the same opens.

A guest strace showed a 53.94 ms wait for logind during the tablet open.
A separate guest function graph trace of `usbhid_open` showed 160.27 ms
on first open, including 105.08 ms in runtime resume and 55.10 ms in
`msleep`. Three subsequent opens slept 54.59, 52.88 and 54.68 ms.
[Linux v6.12 usbhid_open](https://github.com/torvalds/linux/blob/v6.12/drivers/hid/usbhid/hid-core.c#L633-L685)
requests a 50 ms delay when starting polling to drain stale input.
This depends on the device and its state. The figures from different
traces overlap and cannot be added together.

Forcing USB power control on in the disposable guest still gave a
54.88 ms median open against 56.08 ms on auto (five launches each).
Omitting the tablet reduced seat assignment to 9.14 ms but changed
the available devices. Neither change ships. bcon still acquires all
devices before presentation and preserves the seat's permission checks.

### Overlap renderer creation with input

After EGL context creation the GPU worker checks whether the main
thread is still setting up input. If so and the driver advertises
[EGL_KHR_surfaceless_context](https://registry.khronos.org/EGL/extensions/KHR/EGL_KHR_surfaceless_context.txt),
it binds the context without a window, constructs the five renderers
and detaches it before returning. Only the same context and its object
names move to the display thread. The display thread creates the window,
loads its own GLES entry points, sets the viewport and presents normally.
A failure retries setup on the display thread. With fast input or without
the extension, renderer construction stays on the display thread.
No work moves to first key, scroll or image use.

The following comparison isolates this step against the first optimization
described below (release SHA-256 prefixes `635c31fe` → `176ea73d`).
The guests, marker and cache definitions are the same as in the first
study. Each row used ten alternating pairs after priming. Values are
host-visible medians in ms [inclusive quartiles]. Only the first two
rows have bcon startup tracing disabled. Virtio substitutes a virtio
tablet on warm launches and is a scheduling control.

| Backend | Condition | Before | After | Reduction | Wins |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | warm, tracing off | 123.03 [122.62, 123.81] | 118.50 [114.66, 123.44] | 3.68% | 8/10 |
| virgl | warm, tracing off | 207.41 [203.33, 209.46] | 173.88 [172.55, 177.60] | 16.17% | 10/10 |
| llvmpipe | warm | 124.16 [123.99, 129.73] | 120.99 [115.32, 124.19] | 2.55% | 9/10 |
| virgl | warm | 206.83 [205.98, 210.20] | 177.94 [174.74, 180.69] | 13.97% | 9/10 |
| llvmpipe | virtio | 89.99 [88.26, 90.40] | 88.03 [83.95, 90.29] | 2.17% | 6/10 |
| virgl | virtio | 175.81 [173.78, 179.10] | 173.80 [173.31, 179.00] | 1.14% | 6/10 |
| llvmpipe | shader | 197.97 [195.66, 201.90] | 178.42 [177.66, 180.10] | 9.87% | 10/10 |
| virgl | shader | 225.82 [224.07, 232.46] | 186.19 [184.61, 187.76] | 17.55% | 10/10 |
| llvmpipe | cold | 470.67 [467.12, 477.57] | 468.80 [461.40, 474.12] | 0.40% | 6/10 |
| virgl | cold | 347.03 [343.13, 351.02] | 343.08 [341.39, 346.22] | 1.14% | 8/10 |

With tracing on and warm USB input, the early path ran all ten times
per backend. Median time from main to input ready was 77.36 → 76.20 ms
on llvmpipe and 78.26 → 78.44 ms on virgl. GPU worker completion moved
from 42.61 → 53.25 and 31.67 → 54.65 ms respectively, still inside
the input wait. First content drawing began at 93.71 → 85.66 and
142.07 → 111.06 ms. Retirement moved from 102.05 → 96.07 and
185.63 → 154.33 ms. The virgl gain includes earlier modesetting
(112.05 → 92.68 ms). Submission to retirement still took 40.08 ms
on virgl after the change.

With a fresh guest shader directory, llvmpipe still spent 63.34 ms
between grid construction and text draw completion, against 5.29 ms
warm. The new schedule hides explicit setup but cannot eliminate
driver work at first draw. With virtio, input completed at 20.43 and
22.21 ms, before context creation. The early path never ran and the
small differences in that control are inconclusive.

When guest pages were dropped, the GPU worker finished at 279.93 and
159.20 ms, well after input. The early path ran zero times in both
cold rows. Do not attribute these small cold differences to early
renderer construction.

There is a tradeoff. The temporary binding and GLES lookup together
cost 0.71 and 0.79 ms on the worker in warm runs. With tracing off,
warm CPU medians were 90 → 90 and 70 → 80 ms (10 ms resolution).
RSS was 117958 → 118054 and 90852 → 90688 KiB. Minor faults were
16781 → 16547.5 and 8339.5 → 8298.5, with no major faults. With
a fresh shader directory and tracing on, CPU rose 170 → 180 and
80 → 100 ms. This optimization reduces elapsed time when the work
overlaps. It can cost extra CPU during startup.

### Follow-up regression checks

Four separate warm guests exercised both revisions (AB on llvmpipe,
BA on virgl, startup tracing enabled). Both new runs used the early
path. Key statistics use 100 echoes, with timings in ms.

| Backend | First key | Key median | Key p95 | First scroll | Updates / 120 |
| --- | ---: | ---: | ---: | ---: | ---: |
| llvmpipe | 13.21 → 13.81 | 12.16 → 12.07 | 13.23 → 12.92 | 27.67 → 33.32 | 120 → 120 |
| virgl | 39.63 → 34.91 | 18.75 → 18.84 | 21.01 → 20.94 | 55.36 → 56.63 | 119 → 119 |

The slower first scroll on llvmpipe prompted another ten alternating
warm pairs on each backend with tracing off. Each launch dismissed the
alphabet with Enter, waited for the green marker, then immediately ran
the scroll fixture without the 100 echoes. The clock ran from QMP key
injection to the corresponding host image. The first observed scroll
counter was 1 in all 40 launches.

| Backend | First key median [quartiles] | First scroll median [quartiles] |
| --- | ---: | ---: |
| llvmpipe | 12.22 [11.93, 12.33] → 12.27 [12.06, 12.54] | 34.12 [33.87, 37.07] → 33.54 [33.33, 34.51] |
| virgl | 34.43 [34.17, 34.81] → 34.48 [33.98, 35.03] | 51.67 [50.54, 52.18] → 51.99 [51.08, 53.80] |

The llvmpipe delay did not repeat. Virgl scroll rose 0.33 ms with
overlapping quartiles. These samples cannot exclude a small regression.

Every scroll end frame matched a full redraw. All four 30 fps runs
showed 120/120 counters with no mpv drops. All 23 corresponding RGB
captures on each backend matched pixel for pixel, including Japanese,
emoji, IME, Kitty, Sixel and geometry. All ten pairs of priming images
in the incremental comparison matched. A guest-only test library
failed the worker's surfaceless bind on two warm launches per backend.
All four logged the main-thread retry and reached the visible marker.

The default KVM suite passed all 50 scenarios and 1,529 Unicode
width checks. Rust passed 326 tests with 14 ignored. The QEMU Python
suite passed 33 tests. AArch64 GNU cargo check passed with a cross
sysroot. ARM execution, sustained 60 fps and long-term RSS remain open.

On physical Linux and Parallels, check which evdev nodes block, whether
the extension is available and whether the early path runs. Check
viewport and scissor state after rebinding, first input and sustained
playback. The native and Parallels checks at the end of the first study
remain open.

## December 16, 2026 startup on WSL2

The useful endpoint is the PTY worker's green strip on the virtual display.
In ten alternating pairs without startup tracing, warm llvmpipe improved
from 140.40 to 127.69 ms. Warm virgl split the pairs evenly. Neither this
experiment nor a sub-100 ms guest frame would establish 100 ms to visible
shell output on physical hardware.

### Test conditions and controls

Release builds from `4a67a40`, x86-64 Ryzen 9 5950X, WSL2 6.18.58.1,
Debian 13 guest, KVM verified by QMP, four vCPUs, 4 GiB, logind, 1024×768,
100×37 cells. Guest Mesa 25.0.7 used llvmpipe (LLVM 19.1.7) or virgl
with QEMU reporting D3D12 on the RTX 4070 Ti. The latter includes host
readback. Neither backend measures physical scanout.

The original [probe](../tests/automation/README.md#comparing-terminals-in-the-background)
with tracing and three fresh overlays per backend passed all six runs.
Host marker times were 763.72, 612.69, 613.51 ms on llvmpipe and
431.90, 414.87, 436.94 ms on virgl. Some guests overlapped during this
screening. The host `--version` process took 2.70 ms median (quartiles
2.64–2.76, 101 Python subprocess launches with the local QEMU library
path). One glibc `LD_DEBUG=statistics` run counted 2.71 million cycles
before transfer of control, including 0.28 million for relocation.
This omits driver loads later in startup.

Use the [alternating runner](../tests/automation/README.md#alternating-startup-samples)
for the following tables. Each row used one guest and ten measured
pairs after priming both binaries. Order alternated AB/BA, with one VM
at a time. Cold means guest clean caches dropped and a fresh guest Mesa
directory. Shader means only that directory was fresh. Warm retains both.
Host caches, ongoing guest services and driver scheduling remain uncontrolled.
The C timestamp helper replaces the original Python launcher. Compare within
each row. Values are medians in ms [inclusive quartiles]. Wins count
pairs with an earlier marker. Positive percentages mean faster.

| Backend | Cache | Before | After | Reduction | Wins |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | cold | 438.90 [433.77, 446.90] | 433.45 [426.12, 441.78] | 1.24% | 7/10 |
| llvmpipe | warm | 140.40 [137.17, 146.40] | 127.69 [126.16, 128.61] | 9.05% | 10/10 |
| virgl | cold | 354.85 [350.11, 359.57] | 346.21 [344.75, 348.21] | 2.43% | 7/10 |
| virgl | warm | 211.88 [209.99, 212.96] | 210.83 [207.57, 214.17] | 0.50% | 5/10 |

The uninstrumented comparison above used the original release and the
optimized build with timing disabled. Only warm software rendering won
every pair. The cold results are smaller, especially on llvmpipe.
Process medians about 150 ms after detection follow. CPU resolution was
10 ms, excluding the worker. RSS excludes host graphics memory.

| Backend | Cache | CPU ms before → after | RSS KiB | Minor faults | Major faults |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | cold | 250 → 250 | 125476 → 125152 | 17736.5 → 17409.5 | 741 → 739 |
| llvmpipe | warm | 80 → 80 | 118280 → 117990 | 16865 → 16342 | 0 → 0 |
| virgl | cold | 140 → 140 | 91578 → 91626 | 8273 → 8282.5 | 609 → 607 |
| virgl | warm | 70 → 70 | 90888 → 90928 | 8333 → 8355.5 | 0 → 0 |

With detailed tracing on the old and new schedules, marker times were
as follows. These separate guests also show how much llvmpipe depends
on a populated Mesa cache. They cannot isolate the tracing overhead
to sub-millisecond accuracy. Logging occurs after retirement.

| Backend | Cache | Before | After | Reduction | Wins |
| --- | --- | ---: | ---: | ---: | ---: |
| llvmpipe | cold | 444.60 [430.35, 445.36] | 425.35 [423.77, 428.57] | 4.33% | 8/10 |
| llvmpipe | warm | 140.90 [137.37, 146.24] | 129.78 [126.90, 134.13] | 7.89% | 9/10 |
| llvmpipe | shader | 224.48 [221.53, 226.23] | 199.21 [198.02, 204.72] | 11.26% | 10/10 |
| virgl | cold | 358.27 [354.42, 366.33] | 349.49 [348.83, 352.63] | 2.45% | 9/10 |
| virgl | warm | 208.31 [204.76, 211.41] | 207.35 [205.42, 210.36] | 0.46% | 7/10 |
| virgl | shader | 234.98 [232.03, 239.67] | 231.26 [228.43, 234.23] | 1.58% | 7/10 |

The guest totals below run from main to each milestone. Comparing EGL
ready includes work on both threads. Frame start follows PTY processing
in these runs. The flip event can precede or follow host detection on a
virtual display.

| Backend | Cache | EGL ready before → after | Frame start | Retired |
| --- | --- | ---: | ---: | ---: |
| llvmpipe | cold | 257.65 → 248.56 | 299.78 → 284.08 | 382.44 → 367.51 |
| llvmpipe | warm | 89.10 → 78.44 | 105.05 → 90.99 | 112.79 → 100.90 |
| llvmpipe | shader | 105.19 → 79.47 | 132.97 → 107.14 | 198.52 → 173.70 |
| virgl | cold | 169.41 → 163.46 | 255.57 → 245.60 | 308.38 → 298.48 |
| virgl | warm | 81.07 → 79.11 | 138.99 → 139.40 | 180.78 → 181.80 |
| virgl | shader | 82.98 → 80.77 | 156.71 → 153.18 | 208.41 → 204.16 |

### Critical path and stage durations

The following medians use the optimized schedule and the guest monotonic
clock. The first rows have different origins. Exec includes the final
stamp write, close, kernel, loader and Rust startup. The PTY child runs
the Python comparison worker instead of an interactive shell. All other
durations subtract timestamps within each run before taking the median.
Adjacent medians need not add up. L and V denote llvmpipe and virgl.

| Interval (ms) | L cold | L warm | V cold | V warm |
| --- | ---: | ---: | ---: | ---: |
| Launcher to main, estimate | 25.203 | 3.033 | 19.713 | 3.301 |
| Launcher to worker | 137.515 | 35.640 | 106.335 | 36.205 |
| Main to DRM search | 7.253 | 2.467 | 7.472 | 2.453 |
| DRM search and open | 0.553 | 0.461 | 0.623 | 0.470 |
| Session checks and watchers | 3.168 | 0.480 | 1.679 | 0.482 |
| Connectors and display choice | 0.571 | 0.305 | 0.630 | 0.301 |
| Main font file (explicit path) | 2.905 | 1.742 | 3.012 | 2.093 |
| FreeType library setup including call preparation | 2.862 | 0.032 | 3.008 | 0.034 |
| Main face and metrics | 0.602 | 0.131 | 0.598 | 0.137 |
| IME environment and PTY creation | 5.164 | 1.032 | 2.089 | 1.006 |
| TTY keyboard | 0.023 | 0.019 | 0.021 | 0.018 |
| libinput and mouse settings | 82.697 | 67.121 | 76.432 | 67.138 |
| XKB through input ready | 11.081 | 1.945 | 7.621 | 2.129 |
| Fontconfig initialization | 26.737 | 4.122 | 19.941 | 4.302 |
| CJK lookup including waits | 112.159 | 13.233 | 81.869 | 13.379 |
| Emoji lookup | 0.161 | 0.155 | 0.161 | 0.151 |
| Symbols lookup | 1.542 | 1.529 | 1.500 | 1.546 |
| Symbols and CJK face loading | 7.023 | 0.672 | 24.054 | 0.783 |
| GBM device including driver | 149.952 | 20.969 | 129.277 | 20.407 |
| libEGL dlopen | 1.512 | 0.273 | 1.592 | 0.324 |
| EGL symbols | 0.006 | 0.008 | 0.006 | 0.008 |
| eglGetPlatformDisplay | 2.228 | 0.378 | 2.286 | 0.431 |
| eglInitialize | 0.460 | 0.439 | 1.233 | 1.321 |
| eglChooseConfig | 0.013 | 0.013 | 0.021 | 0.022 |
| eglCreateContext | 67.359 | 11.433 | 4.391 | 1.926 |
| Main to graphics worker ready | 245.581 | 40.371 | 158.929 | 31.672 |
| Main to workers joined and faces ready | 245.882 | 76.648 | 159.055 | 77.201 |
| GBM surface | 0.018 | 0.004 | 0.014 | 0.005 |
| EGL window surface | 0.017 | 0.018 | 0.008 | 0.017 |
| eglMakeCurrent | 1.410 | 1.279 | 1.603 | 1.221 |
| GLES symbols and driver queries | 0.989 | 0.450 | 2.510 | 0.451 |
| Initial clear through swap including CRTC save | 1.595 | 1.527 | 0.168 | 1.318 |
| Initial lock through modeset | 0.205 | 0.191 | 30.108 | 29.116 |
| ASCII rasterization and packing | 0.467 | 0.457 | 0.532 | 0.569 |
| Atlas texture setup | 5.219 | 0.321 | 6.035 | 4.787 |
| Shaper and emoji atlas | 0.513 | 0.042 | 0.501 | 0.054 |
| Five renderer constructors | 25.787 | 8.002 | 30.452 | 10.435 |
| Main to visible PTY change processed | 284.077 | 90.990 | 245.599 | 139.398 |
| Main to first frame start | 284.080 | 90.993 | 245.604 | 139.401 |
| Build grid | 1.828 | 1.188 | 2.753 | 1.525 |
| Layer setup, atlas flush and text draw | 80.020 | 5.143 | 0.176 | 0.727 |
| Remaining composition | 0.042 | 0.018 | 0.185 | 0.136 |
| Content eglSwapBuffers | 1.632 | 1.468 | 0.174 | 0.160 |
| Lock and submit | 0.038 | 0.033 | 0.052 | 0.051 |
| Submit to flip event handling | 0.103 | 0.792 | 48.506 | 39.915 |
| Main to retired | 367.512 | 100.903 | 298.481 | 181.804 |

Shader calls including status checks, in ms. Link includes program setup.
These CPU intervals exclude work the driver defers until drawing.

| Program (vertex / fragment / link) | L cold | L warm | V cold | V warm |
| --- | ---: | ---: | ---: | ---: |
| lcd | 7.116 / 0.525 / 10.356 | 5.238 / 0.012 / 1.150 | 7.845 / 0.699 / 11.858 | 5.654 / 0.015 / 1.337 |
| ui | 0.192 / 0.256 / 1.588 | 0.006 / 0.006 / 0.329 | 0.226 / 0.222 / 1.817 | 0.010 / 0.005 / 0.486 |
| image | 0.162 / 0.093 / 1.283 | 0.007 / 0.003 / 0.228 | 0.133 / 0.087 / 1.229 | 0.008 / 0.003 / 0.334 |
| emoji | 0.186 / 0.230 / 1.672 | 0.007 / 0.003 / 0.316 | 0.195 / 0.219 / 1.636 | 0.008 / 0.005 / 0.472 |
| curly | 0.126 / 0.256 / 1.542 | 0.004 / 0.006 / 0.282 | 0.190 / 0.221 / 1.561 | 0.009 / 0.003 / 0.508 |

### Scheduling experiments

The [program loading paper](https://arxiv.org/pdf/2612.23814) motivates
separating pre-main costs from runtime loading. The [Mesa startup
article](https://www.supergoodcode.com/startup/) illustrates overlapping
driver work with independent initialization. This experiment leaves the
system loader, kernel, Mesa settings, shader sources and caches alone.

- The existing GBM worker now creates an EGL display and an unbound
  context. The main thread retains the seat and input devices, selects
  the client API again, creates the window and makes the context current.
  It retries setup locally on failure before using the existing mode
  recovery path. A failed early return releases the unbound context
  and display before dropping GBM. The first modeset and content path
  are unchanged.
- Start the lookup thread first. In one original llvmpipe probe the GBM
  worker started at 9.99 ms, but the lookup thread only entered its
  timed section at 234.38 ms. Even after reordering, CJK lookup can
  spend most of its wall time waiting during driver loading. It would
  be misleading to count that interval as CPU work or add it to GBM.
- A preliminary build with the new worker order and EGL overlap still
  opened the symbols and CJK faces after modesetting. In ten warm pairs
  the marker changed from 138.30 to 132.97 ms on llvmpipe and 217.17
  to 211.94 ms on virgl. The final schedule opens both faces on the
  main thread after input and lookup, before joining the graphics worker.
  This overlaps file access with the cold graphics path. The separate
  trials do not isolate a whole-screen benefit from face loading alone.
- In the cold traces graphics finished last. On warm launches input
  finished around 76 ms, well after the graphics worker. Skipping or
  delaying input setup would move readiness past the first prompt.
  Keep keyboard and mouse initialization, ASCII preload and all five
  renderers ahead of the first frame. The four secondary programs cost
  little on a warm cache. No work was moved to the first key or scroll.
- With warm guest pages but an empty Mesa directory, llvmpipe took
  199.21 ms to the marker versus 129.78 ms with both caches warm.
  Cold text drawing also dominates explicit shader construction.
  Avoid forcing GPU synchronization to assign deferred costs to
  individual calls. On virgl, modesetting and waiting for the flip
  take much longer than the guest draw calls. Host readback is part
  of this test. The virgl warm change is inconclusive.
- The pre-main and libEGL measurements gave little reason to repeat the
  previous size, PGO, earlier GBM start or library read-ahead work.
  No driver-specific paths, external caches or tuning controls were added.

### Driver and failure diagnostics

Separate diagnostic launches wrapped the guest process's dlopen with
CLOCK_MONOTONIC timestamps. One sample per condition, in ms, including
dependencies and initializers. The first launch used the guest's initial
state. The second dropped clean guest caches while retaining the Mesa
directory. The third reused both. The wrapper itself and its output can
perturb scheduling. These samples are excluded from the comparisons.

| Backend | Library | First | Pages dropped | Warm |
| --- | --- | ---: | ---: | ---: |
| llvmpipe | dri_gbm.so | 228.66 | 140.74 | 17.23 |
| llvmpipe | libEGL.so.1 | 1.63 | 1.50 | 0.32 |
| llvmpipe | libEGL_mesa.so.0 | 1.00 | 4.48 | 0.29 |
| virgl | dri_gbm.so | 139.87 | 98.55 | 17.66 |
| virgl | libEGL.so.1 | 1.46 | 1.36 | 0.44 |
| virgl | libEGL_mesa.so.0 | 0.84 | 1.23 | 0.28 |

The dominant library load happened inside GBM creation. For example,
140.74 of 153.84 ms was inside the GBM backend load after dropping
guest pages on llvmpipe. Do not add these times to GBM or EGL.
For a separate failure check the test wrapper made both libEGL names
unavailable only on worker threads. Both llvmpipe launches logged a
main-thread retry and displayed the marker. No wrapper ships with bcon.

### Regression checks and follow-up

All 325 enabled Rust tests passed, including worker trace collection.
Fourteen were ignored. The QEMU Python suite passed 31 tests and the
input helper passed 18. The
default KVM guest passed all 50 scenarios and 1,529 Unicode width
checks, including VT switching, splits, IME, Kitty and Sixel scenarios.
AArch64 GNU cargo check passed with Clang and the local cross sysroot.
There was no ARM execution. Both display backends produced identical
before/after marker PNGs with readable worker text in separate checks.
The ten-pair measurements preceded minor trace cleanup and the
additional initial swap start marker. The finalized runner and rebuilt
binaries were also exercised on both backends.

Additional untraced launches used the usual comparison worker and
Python timestamp helper in a fresh overlay each time. In three llvmpipe
pairs (AB, BA, AB), marker times were 463.49 → 503.86, 499.42 → 450.92
and 506.58 → 467.62 ms. These varied more than the controlled relaunches.
A fresh VM can still regress. Avoid inferring a time bound from this sample.

The first key below dismisses the calibration screen. It includes worker
and host polling time. Subsequent latency samples measure 100 key echoes
per guest. Scroll timing ends at the first observed numbered update.
Each row uses separate guests and the same release binaries as the
additional launches. Times are in ms, before → after.

| Guest and order | First key | Key median | Key p95 | First scroll | Updates seen / 120 |
| --- | ---: | ---: | ---: | ---: | ---: |
| llvmpipe AB | 13.62 → 12.22 | 11.96 → 11.66 | 12.80 → 12.58 | 27.87 → 27.82 | 120 → 120 |
| virgl BA | 38.16 → 36.81 | 18.71 → 18.80 | 21.32 → 21.29 | 53.23 → 52.12 | 119 → 119 |
| virgl AB | 38.63 → 36.23 | 18.48 → 18.62 | 21.14 → 20.98 | 53.78 → 54.95 | 119 → 119 |

All scroll end frames matched a full redraw. The host missed one update
on every virgl run. Virgl key medians rose 0.09 and 0.14 ms, while p95
fell slightly. First scroll moved in opposite directions. These small
samples cannot rule out a latency regression. All six 30 fps mpv checks
met the playback predicate with 120/120 visible counters and no reported
player drops. Sustained 60 fps and long-term memory remain open.

On native Linux, repeat both cold boot and immediate relaunch on
integrated and discrete GPUs. Test logind and the root login service
separately. The latter starts its PTY later. Measure an actual prompt
and first echo on the panel, check refresh phase and VRR, and repeat
VT loss, unplug, unsupported mode and EGL failure recovery. Compare
driver versions, cache permissions, installed font collections and
shell startup files. No user needs a custom driver, loader or kernel.

On Apple Silicon Parallels, build natively and record the guest renderer,
thread handoff, first swap and flip delay. Compare a running VM with
a freshly booted VM, using the same prompt, Japanese input, emoji,
ligatures, Nerd Font icons, split panes, graphics and first scroll.
Treat Parallels capture latency separately from guest timestamps.

## December 15, 2026 console transfers

With no bcon configuration, casty 1.6.1 selected shared memory after a regular
user signed in on the systemd console. It selected inline transfer over a
loopback SSH connection. In both cases Ctrl+V pasted the expected text into
a form and a local HTTP server received the submitted value. Stock mpv 0.40.0
displayed both frames of a color reversal test over direct and shared memory
transfers. The [console test](../tests/automation/README.md#shared-memory-after-console-login)
exercises the same protocol requests without requiring a browser.

A separate unprivileged QEMU/KVM guest used llvmpipe at 1024×768 and a
1000-pixel-wide video at 30 fps. Direct transfer displayed 120/120 counters.
Stock mpv shared memory displayed 114/120 with 14 failed opens including
padding. The [test build with sender synchronization](#who-removes-the-shared-memory-name)
showed 120/120 with no failed opens in another guest. Other VMs were running
on the host. These short samples illustrate the name reuse issue and do not
establish a sustained frame rate.

## December 13, 2026 short trials

### History and glyph placement

Eight alternating release benchmark runs per build used 20,000 history
lines on the host. Median RSS in KiB follows. The final column measures
the process immediately after ED 3. Allocators can keep freed pages.

| History storage | Filled | Searched | Resized | Erased |
| --- | ---: | ---: | ---: | ---: |
| Previous deque | 13,946 | 17,638 | 16,204 | 16,204 |
| Capped growth and shrinking on erase | 13,844 | 17,556 | 16,116 | 14,556 |

Search took 8.23 and 8.22 ms respectively. Resize took 0.92 and 1.01 ms.
A second four-pair run saved 1,716 KiB after erase. A separate prototype
reused pages of 128 row descriptors. It saved only 212 KiB after erase and
increased median resize from 0.43 to 0.55 ms in that trial. Keep the deque,
reuse evicted rows and release excess capacity on explicit erase.

The inverted display exposed a one-pixel difference between grid and
preedit text. The instanced text renderer now rounds both vertex axes to
whole pixels. Mozc's inline composition and candidate list now use the color
atlas for emoji. The apple conversion checks both the inline red apple and
the red and green candidate icons. The old candidate list showed empty boxes
and failed the same check. The rotation check compares 15 captures per orientation with
the upright guest. On two software-rendered functional runs, 49 of 59
captures matched exactly, eight differed only in known dynamic regions
and two btop views required visual review of live data. Comparing the final
candidate fix with the preceding build changed one additional capture.
The preedit suggestions now advance by the grid width (20 pixels per
Japanese character in this fixture). The pixel comparison flagged the
changed spacing and two independent final runs matched throughout the
candidate list. The separate inline caret was in different blink phases.

### Release measurements

One fresh QEMU llvmpipe guest reached PTY creation at 6.77 ms, completed
parallel device and font setup at 233 ms, finished EGL at 335 ms and
retired the first frame at 547 ms on the guest clock. On the host,
launch signal to visible marker took 585 ms. These stages overlap.
Median key-to-visible time was 13.00 ms (p95 13.92 ms), including the
test harness. The median fcitx5 round trip was 0.49 ms. All 120 scroll
updates were observed. The 10,000-line ASCII burst reached its visible
marker in 18.70 ms. Listing 10,000 files took 54.35 ms with a median
child runtime of 38.14 ms. The target of under 50 ms remains open.

The following samples show process memory in KiB before each comparison workload.

| Guest backend | RSS | PSS | LLVM RSS | Graphics RSS | Main heap RSS | Executable RSS | Font files RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| llvmpipe | 129,968 | 124,449 | 56,788 | 13,228 | 28,240 | 5,364 | 1,116 |
| virgl | 92,224 | 86,725 | 40,660 | 12,200 | 14,076 | 5,480 | 1,116 |

The table shows selected mappings. The report also records private clean
and dirty pages, other libraries and anonymous mappings. Heap and anonymous
allocations can belong to drivers as well as bcon. Guest accounting omits
host GPU allocations. The backend difference is not a saving from a code change.

### Four-second virgl playback samples

QEMU used D3D12 on an RTX 4070 Ti. Apply the strict playback predicate
to the numbered frames, maximum gap, duration, transfer errors, player
counters and stereo pulses where present.

| mpv | Kitty transfer | Width | Rate | Observed | Max gap (ms) | Strict result |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| Stock | Direct | 1000 | 30 | 120/120 | 36.77 | Pass |
| Stock | Direct | 1000 | 60 | 239/240 | 23.99 | One player drop |
| Stock | Direct | 640 | 60 | 240/240 | 23.37 | Pass |
| Stock | Direct with HDA | 640 | 60 | 240/240 | 21.96 | Pass |
| Stock | Shared | 1000 | 60 | 240/240 | 19.19 | One shared memory open error |
| Patched | Shared | 1000 | 60 | 240/240 | 20.18 | Pass |
| Patched | Shared | 1280 | 60 | 240/240 | 26.05 | Pass |
| Patched | Shared | 1920 | 60 | 240/240 | 30.07 | One player drop |

Some shared memory runs overlapped a separate software rotation test.
Use these as short correctness checks. A difference of one frame does
not establish a speedup. The HDA pulses followed the video markers by
14.57–19.67 ms in this capture.

### Skipping the screen copy for image updates

A visible image already forces the renderer to rebuild the pane. With a
single visible pane and dirty rows, bcon clears the back buffer and draws
the same layers there, including cursor and IME overlays. The retained
framebuffer becomes invalid until the next full repaint. Split views and
synchronized updates in progress stay on the existing path.

Stock mpv sent direct Kitty graphics in four-second clips. Each entry is
one run. The virgl order was before, after, after, before. The llvmpipe pair ran before then after.
Compute the median of each frame's render plus swap time from
`BCON_VIDEO_TIMING=1`, excluding page flip waits. On llvmpipe, some
work moved from rendering into swap, so rendering alone would overstate
the savings.

| Backend | Width and fps | Median render + swap before (µs) | After (µs) | Frames before | After |
| --- | --- | ---: | ---: | ---: | ---: |
| virgl | 1000 at 60 | 582, 566 | 526.5, 563.5 | 235, 236 | 237, 236 |
| virgl | 640 at 60 | 369, 374.5 | 367, 350 | 240, 240 | 240, 240 |
| virgl | 1000 at 30 | 695.5, 702 | 624, 642 | 120, 120 | 120, 120 |
| llvmpipe | 1000 at 60 | 7869 | 6422 | 229 | 240 |
| llvmpipe | 640 at 60 | 6325.5 | 5152.5 | 240 | 240 |
| llvmpipe | 1000 at 30 | 7597 | 6498.5 | 120 | 120 |

All 30 fps runs passed. The first 640 px virgl run after the change
had a 38.19 ms gap, exceeding the 33.33 ms limit despite showing every
frame. No 1000 px run at 60 fps passed. Even with all 240 counters
visible, llvmpipe recorded one mpv output drop including padding.
The virgl PTY read stage still took about 12.3–12.4 ms at that size
and rate. These short runs do not establish a sustained frame rate.

### Shared memory with stock mpv

The guest reported KVM enabled and virgl on D3D12 with an RTX 4070 Ti.
The test used Debian mpv 0.40.0 with `--vo=kitty --vo-kitty-use-shm=yes`
and enabled remote image access only in the throwaway unprivileged guest.
The [Kitty transport specification](https://sw.kovidgoyal.net/kitty/graphics-protocol/)
uses a POSIX name. Only the command and encoded name travel through the PTY.
The earlier PTY probe counted about 63 reads larger than 4096 bytes per
1000 px frame. A 4 KiB hard limit per syscall would be an inaccurate
model of this setup.

The following medians are in microseconds. Read and conversion include
the shared memory read. The packed prototype reads RGB without conversion.
Upload covers the GL call and may exclude deferred work. Runs in each
pair used fresh virtual machines. The old and packed builds ran in both
orders, with the larger block run between the pairs.

| Width | Path | Read and conversion | Upload | Seen / 240 | Open failures including padding |
| --- | --- | ---: | ---: | ---: | ---: |
| 1280 | 48 KiB to RGBA | 1112, 1122 | 443, 466 | 240, 239 | 2, 4 |
| 1280 | Packed RGB texture | 1466, 462 | 1618, 1616 | 240, 240 | 3, 4 |
| 1280 | 192 KiB to RGBA | 1076 | 450 | 240 | 3 |
| 1920 | 48 KiB to RGBA | 2758, 2371 | 1308, 1445 | 214, 240 | 52, 2 |
| 1920 | Packed RGB texture | 1211, 1464 | 3706, 3667 | 238, 232 | 4, 10 |
| 1920 | 192 KiB to RGBA | 2819 | 1229 | 240 | 1 |

Keep RGBA uploads. Packed textures increased GL submission time on this
driver. Larger reads reduce the number of full or partial blocks for
1920×1080 from 127 to 32 at the cost of 144 KiB more scratch space.
The 1080p conversion time did not consistently improve. Opening a shared
object cannot recover an earlier frame already overwritten by the sender.
All the HD samples in this table missed the strict playback target.

A further run without stage timing showed 240/240 at 720p and 232/240
at 1080p, with six and 33 failed opens respectively, including padding.
At 1000 px with timing enabled, median PTY read time fell from about
12.6 ms for direct transfer to 6 µs for shared memory. The shared 60 fps
run showed all counters but failed two opens. At 30 fps all 120 counters
appeared without errors and passed the strict check.

### Direct Kitty continuations

When the receive buffer contains the entire `Gm=1;` header, 4096 Base64
bytes and the two-byte terminator, decode the payload directly from the
input slice. Strict Base64 validation excludes embedded control bytes.
Incomplete, cancelled, expired and nonstandard chunks retain the usual APC
parser. Size checks, RGB conversion and the final chunk still share the
regular decoder.

An optimized Rust harness replayed a 1024×540 RGB transfer with 540 APCs
through the terminal parser. Each sample comprised 20 frames. The table
gives the median of 11 samples per version in alternating order. This
excludes PTY reads, rendering and presentation.

| Bytes per parser input | Buffered (µs/frame) | Direct when complete (µs/frame) |
| ---: | ---: | ---: |
| 4095 | 987 | 936 |
| 8192 | 646 | 587 |
| 24576 | 608 | 511 |
| 65536 | 594 | 482 |

At 4095 bytes every chunk is split, so treat the small difference as
noise. A short virgl check with stock mpv saw 230 then 233 of 240 frames
at 1000 px, and 240 twice at 640 px. During a separate stream of 640×360
images the p95 key-to-marker time was 47.60 then 42.22 ms. A build
overlapped part of this check. Use the parser results to judge the local
cost of copying.

### Blank screens and short text

Create default rows as a byte per column instead of eagerly allocating
every cell. This applies to initial grids, alternate screens, reset and
new rows on resize. A cut through a span still materializes the row.
Plain rows skip trailing spaces during glyph drawing. Highlighting runs
in the earlier passes, nonblank lines keep full-line shaping, and styled
rows and history retain their normal paths.

An optimized x86-64 Rust harness timed allocation and destruction of
the row deque only. It alternated the two constructors over 11 batches
of 100 grids per version. The figures exclude font and GPU setup, shell
launch and display. Each full cell occupied 48 bytes on this build.

| Columns × rows | Dense rows (µs) | Compact rows (µs) |
| --- | ---: | ---: |
| 100 × 37 | 56.78 | 0.95 |
| 200 × 65 | 289.61 | 1.72 |
| 384 × 108 | 1008.18 | 3.05 |

A first rendering trial overlapped a build and missed one 640 px frame.
The following pair ran on an otherwise idle host with virgl, the optimized
Kitty parser in both builds, and the new renderer and compact initialization
tested first. Render time covers CPU submission including uploads. Swap and
flip waits are separate. The numbered clips ran for four seconds.

| Stock mpv direct Kitty | Median render before (µs) | After (µs) | Frames before | After |
| --- | ---: | ---: | ---: | ---: |
| 640 px at 60 fps | 264.5 | 105 | 240 | 240 |
| 1000 px at 30 fps | 532 | 403 | 120 | 120 |
| 1000 px at 60 fps | 457 | 286.5 | 233 | 231 |

Both builds passed the first two clips. Neither passed the last. The PTY
read stage still took about 12.6 ms per frame at 1000 px and 60 fps.
Both showed all 120 scroll updates and matched the full redraw. ASCII
burst times were 26.77 then 26.75 ms in before/after order. Median key
latency was 20.61 then 20.74 ms, p95 was 23.73 then 22.32 ms. Listing
10,000 files took 79.38 then 85.10 ms, with median process times of
45.23 then 54.23 ms. A single pair cannot isolate the cause of this
difference.

A separate llvmpipe pair showed 54.89 and 55.66 ms for listing and
18.52 and 18.77 ms for the ASCII burst. Japanese output took 18.88 and
18.98 ms, emoji output 19.18 and 19.38 ms. Key p95 was 13.78 and 13.70 ms.
Both builds showed all 120 scroll updates and matched the full redraw.
The measurements support lower rendering cost on sparse screens. They
do not demonstrate faster listings, typing or bulk output.

The 43 standalone guest cases and 33 bcon application comparisons passed.
Among 59 captures, 48 matched exactly and eight differed only within
known variable regions. Two btop screens showed live data changes.
The remaining rg capture showed the new argument in the fixture source.
Replaying rg with the same fixture on the earlier binary matched exactly.

### Reusing direct Kitty RGB storage

Chunked RGB transfers can overwrite an equally sized, superseded pixel
buffer. Each pane keeps at most one spare of up to 8 MiB, shared with
the existing shared-memory path. Deleting images or clearing the last
placement releases the spare. Direct input keeps its existing frame
scheduling. Only complete received pixels count towards the output.
Truncating the previous contents before padding ensures a short final
chunk cannot expose stale pixels.

An isolated optimized x86-64 Rust harness fed 3072 decoded bytes per
chunk into the old and new RGB converters. It alternated the order over
13 batches of 80 frames and kept the previous image alive. Median time
per frame fell from 62 to 48 µs at 640×360, 157 to 121 µs at 1000×562
and 884 to 488 µs at 1920×1080. The harness excludes PTY reads, Base64,
GPU work and display timing.

Two unprofiled virgl cycles per build used the same stock mpv clips
and 100 key presses under 640×360 Kitty load. At 640 px all runs showed
240/240 frames and passed. At 1000 px the original showed 233 frames
twice and the candidate showed 232 twice. Key p95 was 42.41 and 42.04 ms
before, 42.75 and 42.86 ms after. RSS after the second cycle was 96,780
and 96,644 KiB respectively. The candidate used 4,128 KiB more immediately
after the second 1000 px clip. Reuse can retain pixels longer.

A separate profiled virgl pair at 60 fps reduced median RGB conversion
from 325 to 249 µs at 720p and from 844.5 to 659 µs at 1080p.
However, visible frames out of 240 went from 184 to 180 and 65 to 66,
respectively. Neither size passed. The conversion savings justify reuse
as a local optimization. These runs show no consistent improvement in
playback or memory use.

After adding cleanup on the last placement, a fresh virgl run measured
256 µs at 720p and 579 µs at 1080p. It showed 206 and 73 of 240 frames
with no Kitty errors. Both missed the 60 fps target. This was an unpaired
verification run.

A separate trial relayed direct Kitty output through the temporary
scroll reader. Moving reads off the main thread shortened the measured
read stage but delivered only 217 out of 240 frames at 1000 px. A
concurrent build may have affected this exploratory run. Waiting for a
page flip at direct RGB replacement boundaries also showed no clear gain
at 227 frames versus 228. Neither trial changed the default reader.

### Trials left out of the defaults

- A 100 µs wait for short writes in the temporary PTY relay increased the
  median time to show 10,000 ls entries from 56.06 to 56.87 ms over 22
  listings per build. The child took 39.45 and 39.28 ms respectively.
- Filtering repeated empty preedit clears on the IME worker in a combined
  trial did not show an improvement. Median fcitx5 round trip was 0.50 ms
  before and 0.52 ms with the prototype. Other builds ran concurrently,
  so the small difference is inconclusive.
- Replacing the screen shader with a framebuffer blit increased software
  swap time from about 2.11 to 2.46 ms. Key-to-visible p95 was 13.63–14.42
  ms with the shader and 16.42–17.39 ms with the blit. A virgl pair showed
  120 and 118 scroll updates respectively.
- A Cargo package override at optimization level 2 produced 7,120,416
  bytes versus 6,500,992 for the reference release. Applying level 2 only
  to the last rustc invocation produced 6,377,080 bytes and did not predict
  the profile build. Size optimization at level z on selected dependencies
  produced 6,528,072 bytes. Keep the existing release profile.
- A one-off allocator trim returned about 2,060 KiB on llvmpipe and 380
  KiB on virgl. This does not justify trimming on every command.

### Virtual display capabilities

On both QEMU devices a libdrm probe successfully tested the existing
primary plane assignment with an atomic TEST_ONLY commit. A dumb buffer
exported as a DMA-BUF imported on a second DRM file descriptor. The probe
found one primary plane and no connector VRR capability property. It did
not test an external producer, synchronization, zero-copy presentation,
multi-plane scanout, physical input latency or adaptive refresh.

## DRM scheduling and plane experiments

The direct DRM backend in Gamescope and the
DRM backend in Smithay are useful independently of their window protocols.
The links pin the inspected revisions. They do not identify a particular
SteamOS release.

The [eight-trial checklist](roadmap.ja.md#10-drm-固有の最適化) tracks
execution separately from adoption. The notes below group related designs.
Run each prototype against the same baseline in both orders before combining
changes. Record the backend, supported properties, sample counts, timing
distributions, memory, visual checks and decision for each trial. Keep
hardware-only checks open when a guest lacks the required capabilities.

1. **Measure the presentation deadline.** [Gamescope's vblank timer](https://github.com/ValveSoftware/gamescope/blob/b8aaf17081a060613f561f3ad76e214592e5b86f/src/vblankmanager.cpp#L110-L235)
   reacts quickly to expensive frames and decays the estimate on cheaper
   ones. It models VRR separately. [Smithay's Anvil example](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/anvil/src/udev.rs#L1325-L1375)
   illustrates the risk of waiting too long when a copy is needed.
   In [bcon scanout](../src/drm/scanout.rs), retain flip sequence and
   timestamp alongside submission and dispatch time. Verify the clock
   domain before subtracting timestamps. The existing one-second deadline
   detects a stuck flip. It cannot predict refresh. Under continuous load,
   try preparing the next draw while the current flip is pending. Keep
   isolated keys immediate. Measure missed refreshes, key p95/p99, motion
   gaps, extra buffer memory and stale frames against the existing path.
2. **Test buffer ownership before adding planes.** [Smithay's queue](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/drm/compositor/mod.rs#L2445-L2476)
   separates queued work from pending scanout. Its [completion handler](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/drm/compositor/mod.rs#L2622-L2632)
   promotes the pending frame and submits queued work. Try one replaceable
   prepared state only where coalescing is legal. Preserve required image
   frames, synchronized updates and input order. Test VT loss, late events
   and modesets. Compare primary-only nonblocking atomic commits with the
   current event-driven page flips first.
3. **Reuse plane decisions.** Gamescope [invalidates failed layouts on modeset](https://github.com/ValveSoftware/gamescope/blob/b8aaf17081a060613f561f3ad76e214592e5b86f/src/Backends/DRMBackend.cpp#L2896-L2912)
   and [records rejected configurations](https://github.com/ValveSoftware/gamescope/blob/b8aaf17081a060613f561f3ad76e214592e5b86f/src/Backends/DRMBackend.cpp#L3083-L3131).
   Smithay [checks plane compatibility](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/drm/compositor/mod.rs#L695-L728)
   before skipping a test. Start with one opaque, stationary video rectangle.
   Check format, modifier, scaling, rotation, alpha and stacking. Keep the
   terminal plane unchanged on video-only updates. On overlap with IME,
   selection or text, fall back to GPU composition. A later option is
   [Smithay's underlay technique](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/drm/compositor/mod.rs#L2199-L2248).
4. **Separate transport from composition.** [mpv's DRM PRIME overlay](https://github.com/mpv-player/mpv/blob/55de5f1627c4a1b308fb08d420a34d09798a34ec/video/out/hwdec/hwdec_drmprime_overlay.c)
   retains video frames across presentation. [Kitty shared memory](https://sw.kovidgoyal.net/kitty/graphics-protocol/)
   supplies image bytes. A [DMA-BUF](https://docs.kernel.org/driver-api/dma-buf.html)
   experiment needs a cooperating producer, format and layout metadata,
   synchronization and a release signal. Count uploads and copies separately.
   Keep the standard Kitty path for unmodified clients.
5. **Validate VRR on a physical connector.** Check both connector capability
   and CRTC support following the [KMS documentation](https://docs.kernel.org/gpu/drm-kms.html).
   Compare fixed refresh and VRR with single keystrokes after idle, mouse
   motion, scrolling and video. Check flicker and measure input to light.
   The [Presto paper](https://www.yecl.org/publications/yun2017www.pdf)
   motivates examining each synchronization boundary. Its mobile results
   cannot predict bcon latency.

### DRM trial results

Only the framebuffer lifetime change went into the default rendering path.
The release builds use the existing event-driven page flips. No tuning
options were added. See the [guest probe instructions](../tests/automation/README.md#virtual-kms-tests).

**Registration lifetime.** Each GBM surface buffer owns its DRM framebuffer
registration through GBM user data. The displayed and pending frames keep
their respective buffers locked. Recycling a buffer reuses the registration.
Destroying the buffer removes it, so a recycled numeric handle cannot
accidentally identify an unrelated buffer. A debug log count over scroll,
IME, Kitty and Sixel dropped from 148 registrations to 2. Both runs
retired 147 frames. The same process survived three VT round trips.
After termination the guest framebuffer list contained only fbcon.

**Release comparison.** Fresh virgl guests ran the original, candidate,
candidate and original binaries in that order. There were 200 key samples
per variant for each typing case and 22 runs per variant for each output
case. The table pools samples. Percentiles use the sorted value at
floor(p × N) with zero-based indexing. Host activity and guest scheduling
vary. The small differences in elapsed time do not establish a speedup.

| Measurement | Original | GBM reuse |
| --- | ---: | ---: |
| Key to visible, median / p95 / p99 (ms) | 20.91 / 23.95 / 27.58 | 21.02 / 23.73 / 25.56 |
| Typing under load, median / p95 / p99 (ms) | 37.89 / 42.26 / 44.61 | 38.34 / 42.10 / 44.43 |
| 10,000 files, median / p95 (ms) | 84.52 / 89.57 | 84.75 / 100.83 |
| 10,000 lines, median / p95 (ms) | 26.05 / 30.26 | 26.48 / 29.01 |
| Initial guest RSS (KiB) | 92,260 | 92,308 |
| Scroll updates per run | 120, 120 | 120, 120 |
| Stock mpv direct at terminal width, frames out of 240 | 232, 233 | 234, 235 |

**Visual checks.** All 33 application cases passed. One initial mpv
image switch differed in the top left 10×20 image cell, which showed a
cursor and glyph. Four samples per switch across five repetitions on each
build did not reproduce it. With the original comparison rules the repeat
suite had 49 identical captures, eight with only known dynamic regions
and two btop views reviewed separately. The transient remains unexplained.

**Scheduling prototypes.** The temporary prediction used a decaying
maximum of draw and submission cost, a 500 µs margin and the previous
flip dispatch to limit the existing scroll batch deadline. In two
llvmpipe runs per variant, loaded typing p95 went from 20.89 to 28.67 ms.
All virtio sequences were zero. Keep the raw KMS timestamp and dispatch
time separate and revisit timing on a clocked physical output.

Preparing a scroll draw before the previous flip retired never triggered
on llvmpipe, including in the combined prediction trial. In two virgl
runs it triggered only two and five times. Loaded typing median moved
from 36.86 to 30.79 ms, but p95 moved from 43.76 to 43.97 ms. The control
showed 120 and 116 updates and the prototype 117 and 119. There is too
little evidence to keep that scheduling change. These exploratory runs
included tracing and some overlapped other work.

**Isolated KMS experiments.** The probe alternates the test order and
excludes the first two frames of each block. Each comparison below has
48 samples per path. These are virtual driver observations. The test
uses 1024×768 linear buffers and measures from the beginning of submission
work to ioctl return and to page flip dispatch. The transfer cases also
include producer signaling and filling the buffer.

- On virtual KMS (VKMS), legacy flip and nonblocking atomic completion
  medians were 16.64 and 16.63 ms. Passing an already signaled fence
  gave 16.63 ms. No consistent improvement justified changing the default.
  A separate cross-device check passed pending VKMS fences to virtio-gpu.
- Rejecting an unsupported half-width overlay once reduced 100 identical
  test commits to one per layout. The automatic KMS path now caches up to eight rejected regions.
  A two-plane writeback test checked every pixel after three changes behind
  a transparent rectangle and a return to primary-only display. Physical
  overlay cost and real text/IME overlap remain open.
- Both virtual drivers accepted a test-only VRR property update without
  advertising a capable connector. Do not infer variable refresh from that.
- Sharing two DMA-BUFs between a CPU producer and the display process
  avoided a 3 MiB copy per frame. Median time through submission went
  from 287 to 156.5 µs on virtio, 719 to 366.5 µs on virgl and 676 to
  459.5 µs on VKMS. VKMS completion still took about 16.63 ms. The sender
  uses inherited buffers and explicit release tokens. This does not
  measure mpv, GPU decode or standard Kitty transport. A cooperating
  player and buffer exchange protocol remain future work.

## Short writes during scroll rendering

[WezTerm's PTY reader](https://github.com/wez/wezterm/blob/20240203-110809-5046fc22/mux/src/lib.rs#L266-L329)
forwards output through a socket pair to a parser thread. The
[parser](https://github.com/wez/wezterm/blob/20240203-110809-5046fc22/mux/src/lib.rs#L138-L235)
can group actions before delivering them. In bcon, parsing stays on the
main thread so synchronized updates, response ordering and keyboard
input keep the same boundaries.

During an eligible single-pane scroll, four consecutive short PTY reads
(under 2 KiB each) allow a temporary reader to take over the master.
It combines immediately available bytes up to 64 KiB and forwards
them through a bounded Unix socket. Only the reader can block on a full
socket. The main thread continues to send input directly to the
nonblocking PTY. A 50 ms quiet interval ends the reader without holding
back any data. The main thread consumes the queued tail before resuming
direct reads. A failed thread or socket setup leaves direct reads active.
An always-on reader improved ls but cost time on large ASCII bursts in
initial trials. This is why the switch depends on the write pattern.

### Before and after

Four sequential fresh QEMU/KVM guests ran
`BCON_LISTING_TIMING=1 tests/automation/qemu/compare --term bcon --only listing burst flood scroll`
with llvmpipe. The baseline already prefetched output between rendering
stages. Each row gives medians in milliseconds. The calls column counts
read-like calls across all terminal threads during the 11 listings.

| Temporary reader | ls command | ls visible | ASCII burst visible | Parser reply | Calls |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 46.37 | 59.34 | 23.16 | 2.50 | 24671 |
| On | 39.02 | 53.50 | 23.45 | 2.75 | 18038 |
| On | 39.91 | 55.27 | 23.90 | 2.66 | 17883 |
| Off | 48.31 | 63.26 | 24.13 | 2.38 | 25907 |

Across 22 listings per build the command median fell from 47.19 to
39.16 ms and the visible median from 62.09 to 54.34 ms. The command
ranges were 44.29–53.48 and 33.55–43.60 ms. Median child CPU fell
from 44.49 to 38.07 ms. Key to command stayed close at 1.87 and
1.89 ms. The estimated interval after command completion grew from
11.83 to 13.55 ms as the producer finished earlier. Final rows and
history screenshots were byte-identical. All guests showed all 120
paced updates.

The ASCII burst medians were 23.96 and 23.68 ms, with maxima of
25.51 and 36.16 ms. Parser reply medians were 2.44 and 2.71 ms on
only six samples per variant. A follow-up ran `--only flood --cycles 12`
on four fresh guests in on/off/off/on order. With 72 samples per build,
median parser reply was 2.57 ms before and 2.59 ms after. Nearest-rank
p95 went from 3.38 to 3.45 ms and maximum from 4.59 to 3.87 ms.
No sample exceeded 5 ms. This is a parser test, so it leaves the
visible ASCII burst outlier above unexplained.

The guest scheduler and syscall probe from [the initial investigation](#where-listing-time-goes)
was repeated after this change. Each of 11 commands still issued 10,000
writes. Median total time inside writes fell from 37.34 to 31.74 ms,
time asleep inside writes from 1.61 to 0.51 ms and scheduled time from
35.28 to 31.06 ms. These traced runs include instrumentation and were
taken separately. Both scheduling and work while running matter.

### Six-terminal listing comparison

A separate sequential run used
`BCON_LISTING_TIMING=1 tests/automation/qemu/compare --bench`. Each
terminal passed the final-row and history checks. All 11 listings per
terminal showed intermediate output. These are medians in milliseconds,
with a clock offset half range below 0.4 ms. Each column summarizes its
own samples, so column medians need not sum to the last column.

| Terminal | Key to command | Command | End to screen | Key to screen |
| --- | ---: | ---: | ---: | ---: |
| bcon | 1.90 | 38.17 | 13.98 | 55.52 |
| Alacritty | 1.33 | 40.48 | 25.11 | 68.08 |
| foot | 1.27 | 42.94 | 25.07 | 69.26 |
| WezTerm | 1.40 | 42.61 | 27.03 | 71.62 |
| Ghostty | 2.07 | 43.69 | 40.91 | 84.76 |
| kitty | 1.39 | 42.62 | 36.65 | 85.78 |

These results apply to this VM and this plain ls workload. bcon used
the guest console and llvmpipe. The other clients ran under Weston.
bcon led the command and visible intervals in this run. The gap to
Alacritty on the command was only 2.31 ms. With synchronized updates
bcon took 44.45 ms for the command and 56.69 ms to display it. The
temporary reader only starts during ordinary scrolling.

After testing the initial Mozc request, we reran just the listing
case in reverse terminal order with the default IME settings. All six
passed. Command and visible medians in milliseconds were Alacritty
40.99 / 70.21, foot 41.39 / 65.39, Ghostty 49.08 / 90.97, WezTerm
39.94 / 70.61, kitty 46.39 / 95.00 and bcon 39.69 / 58.67. The
command lead over WezTerm was only 0.25 ms in this run. The measurement
supports a faster bcon than the earlier build, with less evidence for
a stable ordering among the fastest producers.

bcon's separate 100-key visual latency test had a 13.32 ms median
and 19.22 ms p95. During continuous scrolling key p95 was 26.03 ms
and click p95 was 20.52 ms. Inspect each interval individually.
Disabling fcitx5 in an isolated diagnostic reduced key-to-command
from 1.92 to 1.20 ms. The normal benchmarks retain Japanese input.
No key bypass or change to the user's shell or ls is required.

### First key and warm input with fcitx5

In the QEMU Japanese profile, fcitx5 sometimes loaded the Mozc add-on
while the first Return was waiting for a reply. The guest daemon log
reported load completion within 1 ms of the reply in two traced boots.
The [fcitx5 preload timer](https://github.com/fcitx/fcitx5/blob/master/src/lib/fcitx/instance.cpp#L1523-L1547)
can initiate this work after startup. With preloading disabled in a
disposable guest, the first request took 0.60 ms but a subsequent request
at the Japanese input switch took 233 ms.

When the active fcitx5 group includes Mozc, bcon sends the read-only
[configuration request](https://github.com/fcitx/fcitx5/blob/master/src/modules/dbus/dbusmodule.cpp#L390-L417)
that makes compatible versions resolve the Mozc engine. bcon requests
no reply. There is no synthetic keystroke or input method change.
This shifts initialization work earlier and may increase CPU and memory
use in the shared daemon. Group discovery runs after connection and
fails quietly on unsupported controllers.

With IME enabled in an active non-root session, bcon starts preparing
an unfocused input context on the existing session bus alongside GPU
initialization. The first pane can use it if it is ready and the foreground
group passes the usual ownership check. Otherwise the normal connection
path runs. This leaves login consoles and private bus startup unchanged.

The first key can queue behind the focus reply while the daemon loads
Mozc. With `BCON_LATENCY=1`, compare the focus duration with the key
round trip and the time to write to the PTY. The key round trip starts
only after the IME thread can dispatch that key.

Run `BCON_LATENCY=1 tests/automation/qemu/compare --term bcon --only ime latency`
on fresh boots. The table compares earlier builds with the request
enabled and disabled. The current build selects it automatically.
The first request here is the Return used to finish screen calibration.
Its duration depends on the phase of daemon initialization. An earlier
or later key can miss the stall even without preloading. Warm columns
are medians for 100 further key presses. All times are milliseconds.

| Early load | First fcitx5 call | Warm fcitx5 call | Queue | Send including IME |
| --- | ---: | ---: | ---: | ---: |
| On | 0.464 | 0.498 | 0.17 | 0.68 |
| Off | 203.206 | 0.470 | 0.18 | 0.67 |
| Off | 179.130 | 0.470 | 0.17 | 0.68 |
| On | 0.536 | 0.458 | 0.16 | 0.67 |
| On | 0.518 | 0.479 | 0.17 | 0.69 |

All five IME cases passed. Preedit and conversion images were identical
across boots. The warm input measurements show no consistent improvement.
The request timer covers the D-Bus call. Send also includes key dispatch,
thread wakeups and acceptance into the PTY input queue.

With automatic group detection, three fresh boots of the Japanese
profile recorded one preload request each. The first calls took 0.548,
0.501 and 0.559 ms. All three preedit and conversion screenshots matched
the earlier shared session. A guest with only keyboard-us in its active
group recorded no preload request. With 300 warm keys the pooled fcitx5
median was 0.492 ms, send 0.68 ms and visible response 13.37 ms
(p95 18.97 ms). Adding `listing` and `BCON_LISTING_TIMING=1` gave
33 listings with medians of 1.96 ms to command start, 37.89 ms for
ls and 54.46 ms to the final frame. The group query runs on IME
connection. No command start or exit hook is involved.

### Avoiding redundant frames on ordinary keys

With fcitx5 active, a plain English key can produce an empty candidate
list after the key has been forwarded. Clearing an already empty overlay
scheduled a frame before the PTY reply. A separate trace found one swap
between the PTY write and the first output on every measured key.
The renderer now invalidates the overlay only when there was something
to clear. The physical key still goes through fcitx5.

On December 13 we ran fresh QEMU/KVM guests with llvmpipe in updated,
original, original, updated order. We used `BCON_LATENCY=1` and
`BCON_LISTING_TIMING=1` with `--term bcon --only latency ime listing`.
Both builds included automatic Mozc loading. The table pools 200 key
presses per build in milliseconds.

| Interval | Original median / p95 | Updated median / p95 |
| --- | ---: | ---: |
| fcitx5 call | 0.488 / 0.614 | 0.495 / 0.641 |
| PTY write to output detection | 2.36 / 3.07 | 0.22 / 0.27 |
| Output detection to draw start | 1.52 / 2.31 | 0.00 / 0.00 |
| Guest input to page flip | 10.52 / 11.95 | 4.72 / 6.57 |
| QMP input to visible color | 17.69 / 19.65 | 12.70 / 16.64 |

The wait rounded to zero at 0.01 ms precision. Guest and host timers
have different endpoints. Neither measures physical display latency.
The final frame for a 10,000-entry listing took 53.69 and 53.31 ms
respectively over 22 samples per build. Preedit and conversion screenshots
matched across the four boots.

We reversed the order for a second series, enabled frame timestamps
and included `typing` and `click` during continuous scrolling. Each
original boot presented 200 frames for 100 ordinary keys. Both updated
boots presented 100. Over 200 samples per build the median key response
during scrolling fell from 19.48 to 13.86 ms (p95 from 25.43 to 20.01 ms).
Click medians were 14.31 and 13.98 ms. Click results varied between
boots and do not establish a speedup. The QEMU profile suite checks
the frame count independently of wall-clock performance.

### Private IME scheduling experiment

A private launcher can report success before fcitx5 owns its D-Bus
name. Two early trials recorded just 53 and 54 calls per 100 presses
during a connection retry. We discarded those trials. The background
connector now waits for registration within its existing timeout.

On December 13 we tested placing the private fcitx5, D-Bus daemon and
bcon IME worker on one logical CPU in a prototype. Fresh QEMU/KVM
guests with llvmpipe ran two series with early Mozc loading. We reversed
the order of the settings in the second series. Each setting had 400
warm key presses, 44 listings and 200 keys and clicks during scrolling.
Times are pooled medians in milliseconds. Send includes the fcitx5 call.

| Scheduling | fcitx5 | Send | Visible | Visible p95 | Key during scroll | Click during scroll | ls visible |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Normal | 0.478 | 0.66 | 13.80 | 19.11 | 19.13 | 14.68 | 53.97 |
| Same CPU | 0.304 | 0.50 | 17.89 | 19.13 | 19.42 | 13.97 | 54.45 |

The guest page flip stage had medians of 0.12 and 3.40 ms respectively.
Visible times also include host frame polling. Faster dispatch did not
translate into a faster visible response, so we dropped CPU pinning.
Existing session daemons and commands keep their normal scheduling.

## PTY reads and ls output

The December 13 follow-up compared bcon with and without 24 KiB
read-ahead in its existing 64 KiB buffer. The normal text parser still
checks its deadline every 4 KiB. No additional wait is needed for a short
read. The Kitty decoder can still request a full buffer. The design was
informed by [foot 1.21.0](https://deb.debian.org/debian/pool/main/f/foot/foot_1.21.0.orig.tar.gz)
(`terminal.c` and `config.c`). Its 24 KiB read size, loop limit and render
timers are separate decisions. Only the read size carried over.

Run the following on an otherwise idle host. The listing tests use
10,000 filenames and check both the visible rows and scrollback.

```sh
tests/automation/qemu/compare --term bcon foot --only listing syncls buffered bdir burst typing click scroll --repeat 2 --reverse-even
```

This first comparison isolated read size before tuning scroll batching.
Each row below used a fresh KVM guest. Durations are medians of 11
samples in milliseconds. The drain test reads ls output in Python from a
second PTY without rendering. The command interval ends when ls exits.
The visible interval starts at key injection and ends at the observed
final screen. Sync wraps the same ls in DEC mode 2026, leaving its
stdout buffering alone. All sync runs had zero observed partial listings.

| Read size | Drain | ls command | ls visible | Sync command | Sync visible | ASCII burst visible | Burst read calls |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 KiB | 39.24 | 46.39 | 59.69 | 45.69 | 56.74 | 19.24 | 2623 |
| 24 KiB | 39.26 | 51.01 | 68.41 | 44.69 | 57.89 | 19.26 | 1721 |
| 24 KiB | 39.58 | 48.66 | 63.82 | 44.55 | 55.96 | 19.21 | 1773 |
| 4 KiB | 39.65 | 49.40 | 64.99 | 44.95 | 59.13 | 23.30 | 2636 |

The final column counts terminal process read-like syscalls across
11 ASCII bursts. Read-ahead removed about a third of them. Loaded key
p95 was 20.57 / 24.49 / 20.31 / 24.76 ms in the same order, click p95
20.01 / 20.16 / 19.30 / 19.61 ms. All runs observed 120 of 120 paced
updates. The results do not establish faster plain ls. Its writes are
small enough that increasing the read ceiling rarely helps. The host
GNU ls 9.7 trace for the same filenames counted 10,000 writes of 21 bytes
on a PTY and four writes with `stdbuf -o64K`. The guest measurements
include scheduling and PTY backpressure. The Python reader is a control
with its own cost. The difference between the two medians cannot measure
GPU time or the remaining optimization headroom.

An initial experiment tried a ten-read limit and sub-millisecond waits
using ppoll. The earlier 300 µs setting in the scroll experiment below
had rounded up to 1 ms in poll. Neither a 500 µs settle interval with
an 8.3 ms cap nor sleeping after small reads produced a consistent win.
The poll timeout, maximum deadline and input priority remain unchanged.

### Separating buffering from display updates

Before the final batching change, a sequential six-terminal run yielded the following medians
under QEMU/KVM with software rendering. bcon and foot both ran at
100×37. Each case used 11 samples. All times are milliseconds.

| Condition | bcon command | foot command | bcon visible | foot visible |
| --- | ---: | ---: | ---: | ---: |
| Separate PTY, Python reader | 38.66 | 39.40 | — | — |
| Plain ls | 50.46 | 41.04 | 65.20 | 62.62 |
| Same ls, synchronized updates | 44.02 | 42.85 | 58.47 | 61.60 |
| 64 KiB buffering only | 14.70 | 13.33 | 25.99 | 33.78 |

Both terminals showed intermediate rows in all 11 plain runs and none
in the synchronized runs. With plain ls, bcon recorded 21,710 read-like
calls and foot 22,583 over the 11 runs. A lower syscall count alone does
not explain the faster producer on foot. Deferring presentation narrowed
the guest command gap from 9.42 to 1.17 ms. This is consistent with
rendering or presentation competing with the producer and PTY drain.
It does not identify the exact stall. Changing the producer's write
pattern had a larger effect than suppressing intermediate renders.
Keep normal ls semantics and profile time away from PTY reads during
frame submission to identify the source of backpressure.

### Reading during scroll rendering

The comparison worker starts ls directly from Python. On an interactive
shell the shell launches ls after the shell's own exec has replaced the
terminal's address space. Neither case copies bcon's heap on each ls.
In a diagnostic KVM run, time to return from Popen was 0.52 ms on bcon
and 0.58 ms on foot. Linux schedstat reported median runnable queue waits
of 0.03 and 0.05 ms, respectively. Those samples give little reason to
optimize fork for this workload.

During single-pane text scrolling, make one nonblocking PTY read before
drawing, one after pane rendering and one before swap, space permitting.
Append to the existing 64 KiB buffer. Leave parsing and synchronized
frame boundaries to the next event loop pass. Skip this path for input,
expected echo, synchronized frames and images. Extending the batching
deadline to 24–64 ms in separate trials reduced intermediate updates
without a consistent advantage. Keep the existing deadline.

Four fresh KVM guests ran `--only listing burst flood scroll` in the
order shown below. Each timing is a median in milliseconds. Child CPU
is the median of per-run user plus system time. Switches are voluntary
context switches per child. Each guest ran 11 listings, 11 ASCII bursts
and three parser reply probes.

| Reads during rendering | ls command | Child CPU | Switches | ls visible | Burst visible | Parser reply |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Off | 49.53 | 45.70 | 3 | 63.23 | 21.64 | 2.77 |
| On | 45.79 | 43.53 | 2 | 58.26 | 19.08 | 2.66 |
| On | 45.74 | 43.78 | 2 | 58.29 | 23.84 | 2.72 |
| Off | 48.04 | 44.40 | 3 | 62.30 | 23.07 | 2.49 |

Pooling 22 runs per build gave 48.54 → 45.79 ms to exit and
62.39 → 58.28 ms to the final screen. All runs showed intermediate
output. All four guests displayed 120 of 120 paced updates. The final
listing and history screenshots matched byte for byte. Burst and parser
results varied across guests. The switch counts are consistent with less
backpressure but cannot show where or how long a write blocked.

A separate sequential `--bench` run used QEMU/KVM with software
rendering and Weston for desktop clients. Each terminal passed the
listing and history checks, with partial listings observed in 11/11 runs.
The following are medians in milliseconds. Different presentation paths
and screen sampling affect visible times. These are guest results only.

| Terminal | ls command | ls visible |
| --- | ---: | ---: |
| bcon | 46.12 | 58.23 |
| foot | 42.33 | 65.57 |
| WezTerm | 38.60 | 66.39 |
| Alacritty | 44.03 | 66.95 |
| Ghostty | 43.00 | 87.46 |
| kitty | 45.12 | 91.73 |

bcon displayed the final rows first but still had the longest command
interval. Median child CPU was 43.62 ms on bcon and 41.37 ms on foot.
Direct tracing of PTY write stalls remains open.

### Where listing time goes

The comparison uses the same Python worker on each PTY. A guest Linux
trace with syscall entry and exit, process creation and exec events
showed the following for one bcon run.

```text
bcon 824  →  /usr/bin/python3.13 853  →  vfork  →  exec /usr/bin/ls 926
```

Before the workload, bcon's RSS was 130,888 KiB and the worker's RSS
was 15,540 KiB. The worker had no mapping of the bcon executable.
The interval from vfork entry to the ls exec event was 0.40 ms.
The corresponding foot and WezTerm samples took 0.42 and 0.51 ms.
Each final traced ls made 10,000 writes of 21 bytes. Summing syscall
entry-to-exit intervals gave 39.03 ms on bcon, 37.70 ms on foot and
33.78 ms on WezTerm. These are individual traced runs with instrumentation
overhead. They include CPU work and scheduling inside writes. Isolating
time asleep on a full PTY still requires scheduler events.

A second trace paired write entry and return with sched_switch and
sched_wakeup. All 11 samples per terminal contained 10,000 writes.
The table shows independent medians of per-command sums within writes.
Scheduled time includes interrupts and tracing overhead. A sleeping
task is counted until wakeup, then as runnable until switched back in.

| Terminal | In write ms | Asleep ms | Runnable off CPU ms | Scheduled ms |
| --- | ---: | ---: | ---: | ---: |
| bcon | 37.343 | 1.605 | 0.012 | 35.279 |
| foot | 37.385 | 0.000 | 0.021 | 36.957 |
| WezTerm | 30.921 | 2.269 | 0.071 | 28.208 |

Most time in write was spent scheduled. The order varied between runs
and tracing adds overhead, so these figures cannot establish the cause
of the entire command gap.

To estimate the separate intervals on an otherwise idle host, run

```sh
BCON_LISTING_TIMING=1 tests/automation/qemu/compare --term bcon foot wezterm --only listing
```

The clocks are sampled over SSH outside the key timers. For each trial,
align the command start to the host clock, add its elapsed time and
compare the resulting end time with the first observed final rows.
The command includes launch, PTY writes and waiting for exit. The final
interval includes worker activity, presentation and QMP sampling. Each
column below is a separate median of 11 paired observations from an
initial diagnostic run. Column medians need not add up to the total.

| Terminal | Key to command ms | Command ms | End to screen ms | Key to screen ms |
| --- | ---: | ---: | ---: | ---: |
| bcon | 1.96 | 46.10 | 12.07 | 59.93 |
| foot | 1.30 | 44.13 | 20.16 | 68.84 |
| WezTerm | 1.32 | 44.58 | 28.13 | 71.99 |

The measured clock offset half ranges were under 0.5 ms. A shorter
post-command interval outweighed bcon's longer command interval here.
The comparison cannot attribute the difference to any one component
of the display path. Retrying short PTY reads with spins, yields or
brief polls did not reliably improve both intervals. Pinning the
producer and reader to the same guest CPU raised command time to
75.60 ms. Leave affinity and the scheduler policy unchanged.

### Keeping the scroll deadline across short reads

Read-ahead alone increased slow replies in the `flood` case. For the
final build, start batching after three scrolled lines in a single pass
or when more data is queued. A short trailing scroll keeps the original
deadline. Unqueued single lines and pairs on an idle terminal take the
immediate path. Input, expected echo, synchronized frames and images
retain their previous handling. A quiet interval still ends the batch.

The guest wrote 10,000 ASCII lines per sample and timed the cursor
position reply. The earlier builds each ran nine cycles in one fresh
guest and twelve in each of two others. The final build ran twelve
cycles in each of three fresh guests. Each cycle contains three samples.
Use `tests/automation/qemu/compare --term bcon --only flood --cycles 12`.

| Build | Samples | Median ms | p95 ms | Over 5 ms |
| --- | ---: | ---: | ---: | ---: |
| Original 4 KiB | 99 | 2.67 | 4.22 | 3 |
| Read-ahead only | 99 | 2.61 | 8.63 | 10 |
| Read-ahead and scroll batching | 108 | 2.63 | 3.81 | 0 |

These are short guest trials and measure processing through a reply.
A final bcon-only `--bench` run measured plain ls at 47.90 ms to exit
and 61.30 ms to visible completion, synchronized ls at 43.72 / 57.66 ms,
and buffered ls at 14.53 / 27.92 ms. The separate PTY reader took
39.59 ms. Visible ASCII, Japanese and emoji burst medians were 23.38,
24.09 and 24.00 ms. The ASCII case counted 1,651 read-like calls.
Loaded key and click p95 were 25.12 and 20.00 ms, and the host saw
120/120 scroll updates. Plain ls remains within the previous range.
The foot results above were collected in the earlier run.

## Small scrolls and large bursts

These December 13 follow-up runs over 3783edb supersede the earlier
experimental default. bcon now allocates a spare RGBA8 framebuffer on the
first eligible scroll when it costs at most 8 MiB (3 MiB at 1024×768).
The renderer enforces this limit automatically. Once
either the shift or the repaint exceeds a quarter of the rows, draw the
whole screen. A rapid burst can cross that threshold before the first
copy. Each copy clears the margins, which can hold ink of an older frame.

The offscreen benchmark now compares 12 and 98 characters per row at
three step sizes, including the final framebuffer blit and GL completion.
It verifies the last frame against full redraw. These are host timings,
independent of QEMU and physical scanout.

| Renderer, 98 characters | Rows | Redraw p50 ms | Copy p50 ms | Circular texture p50 ms |
| --- | ---: | ---: | ---: | ---: |
| llvmpipe | 1 | 4.815 | 2.688 | 3.096 |
| D3D12 RTX 4070 Ti | 1 | 0.422 | 0.368 | 0.315 |
| D3D12 RTX 4070 Ti | 30 | 0.483 | 0.511 | 0.484 |

For 12 characters, a one-row copy took 2.293 vs 2.323 ms on llvmpipe
and 0.418 vs 0.404 ms on D3D12. A concurrent retest with several guests
running measured 0.419 vs 0.467 ms for dense redraw vs copy on D3D12,
and 2.486 vs 2.722 ms for sparse redraw vs copy on llvmpipe. The GPU
advantage varies with load.
The circular texture needs only one source image but splits presentation
at the wrap point. Its results varied by backend, so it stays in the
benchmark. The forced 30-row copy demonstrates why the live cutoff matters.

Four QEMU runs alternated the setting to check the cost of enabling it.
Times are milliseconds. All four observed 120 of 120 paced scroll updates.

| Reuse | Key to 10k lines visible | ls -1 | Key p95 under load | Click p95 under load |
| --- | ---: | ---: | ---: | ---: |
| Off | 24.62 | 70.32 | 26.85 | 28.09 |
| On | 23.95 | 70.53 | 26.08 | 20.53 |
| On | 25.48 | 67.38 | 26.13 | 21.59 |
| Off | 25.12 | 69.73 | 25.64 | 21.62 |

Three additional traced cycles recorded 120 guest retirements and 120
observations each. The longest host poll gaps were 6.4–8.0 ms and the
longest guest frame gaps were 20.2–21.9 ms. The earlier 101/120 sample
remains unexplained. A guest retirement cannot establish photon latency.

### Equal grid comparison

Run the four-terminal command in the [automation guide](../tests/automation/README.md)
with `--repeat 2 --reverse-even`. Both rounds used the same 1024×768
virtual display, primary font and 100×37 grid. The virtual mode reports
75 Hz. Weston runs outside the client startup and memory measurements.
Rio uses software Vulkan. Each cell gives the two observations in run
order. All durations are milliseconds. See the earlier trial below for
the timing boundaries. Two runs cannot establish a reliable ranking for
close results.

| Metric | bcon | foot | Alacritty | Rio |
| --- | ---: | ---: | ---: | ---: |
| First marker | 602 / 614 | 229 / 232 | 303 / 330 | 425 / 466 |
| Terminal PSS KiB | 124681 / 124594 | 6712 / 6733 | 94896 / 95010 | 85995 / 86232 |
| ls -1 | 65.56 / 66.30 | 72.30 / 61.45 | 66.55 / 66.24 | 78.25 / 85.22 |
| Key to 10k lines visible | 23.77 / 20.05 | 25.88 / 24.10 | 41.98 / 40.46 | 42.08 / 41.39 |
| ANSI to cursor reply | 4.76 / 4.24 | 6.03 / 5.17 | 17.90 / 15.34 | 18.18 / 18.85 |
| CJK to cursor reply | 11.94 / 4.23 | 12.76 / 11.99 | 14.92 / 18.07 | 25.83 / 30.98 |
| Emoji to cursor reply | 6.77 / 5.53 | 8.49 / 9.10 | 19.31 / 17.76 | 24.66 / 29.29 |
| Key p95 under load | 25.86 / 25.76 | 34.99 / 26.50 | 36.95 / 33.62 | 56.24 / 53.60 |
| Click p95 under load | 27.79 / 20.87 | 29.75 / 32.30 | 36.71 / 36.92 | 55.64 / 59.24 |

Separate 30 Hz Sixel preview trials measured input p95 of 23.89 / 24.03
for bcon and 24.77 / 27.08 for foot. Other build and test work overlapped
some trials. A traced bcon launch reached the main font at 5.98 ms and PTY
at 7.08 ms. Input, fallback fonts and GBM completed concurrently at 213,
217 and 223 ms. EGL was ready at 312 ms, the first pane at 455 ms, the
screen blit at 483 ms and retirement at 520 ms. Device and graphics setup
dominate this sample. A fast child launch alone cannot close the startup gap.

### Six-terminal regression run

A subsequent sequential `tests/automation/qemu/compare --bench` run used
the same virtual display. The last ASCII capture now checks all 70 digits
on every interior row. The harness parks the pointer outside the text
before timing and omits the relative time label when a workload fails
its display check. This run used the default terminal settings of the
fixture. The first guest boot overlapped the tail of an application test.
Durations below are milliseconds. Burst columns are key to visible marker,
with 11 samples per median. Input columns are p95 during continuous output.

| Terminal | Grid | ls -1 | bdir | ASCII | Japanese | Emoji | Key | Click | Observed / 120 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| bcon | 100×37 | 63.72 | 29.40 | 20.01 | 24.11 | 24.69 | 25.77 | 25.89 | 120 |
| foot | 100×37 | 64.45 | 35.58 | 24.43 | 40.71 | 30.15 | 31.38 | 31.46 | 120 |
| Alacritty | 100×37 | 66.69 | 41.28 | 42.59 | 36.95 | difference | 32.30 | 33.69 | 120 |
| kitty | 102×40 | 92.08 | 62.22 | 35.90 | 35.37 | difference | 56.46 | 56.51 | 81 |
| Ghostty | 102×40 | 87.01 | 53.02 | 56.19 | 77.85 | 89.98 | 84.16 | 84.26 | 112 |
| WezTerm | 100×39 | 70.29 | 43.37 | 73.01 | 71.03 | difference | 48.14 | 47.64 | 105 |

For bcon, QMP observed partial output in all 11 plain listings, two of
11 buffered listings and zero of 11 bdir listings. The final trial of
each checked the filenames again after scrolling back. Marker observation
counts can include host sampling effects. Results here describe the
whole guest path and cannot establish bare-metal performance. The
tightest race was plain ls. The order-reversed trial above shows why
one run is insufficient for that comparison.

### Processing and memory

Thirty release processes per version measured 10,000 lines after the
circular row change. Median ANSI time fell from 3.316 to 1.218 ms with
shortcuts for complete common SGR sequences. CJK fell from 1.011 to
0.731 ms with runtime SSSE3 dispatch on long ordinary wide runs.
Short inputs, other CPUs and exceptional scalars retain scalar handling.
Emoji mix went from 1.784 to 1.711 ms after narrowing variation checks.
ASCII was 0.470 vs 0.468 ms. These isolate parsing and grid updates.

Run `cargo test --release --locked --bin bcon bench_history_memory -- --ignored --nocapture`
to search 20,000 history rows and shrink 100 columns to 80 without new
wraps. Reading compact spans directly reduced search from 88.44 to 7.28 ms
and preserving fitting rows reduced resize from 197.25 to 0.74 ms. RSS
before search, after search, after resize and after clearing history went
from 13336 / 111200 / 277720 / 277720 to 12928 / 16748 / 15280 / 15280 KiB.
This process excludes GPU resources. Full reflow still expands logical
lines. Defer page allocation changes until that case is profiled separately.

A bounded eight-buffer PTY reader thread increased median time for 30,000
mixed lines from 31.31 to 33.05 ms in eight alternating trials. A separate
guest trial changed the read quantum from 4 to 16 KiB, the deadline from
1 to 0.75 ms and the scroll wait cap from 12 to 8 ms. Plain ls fell from
71.06 to 66.31 ms but visible burst time rose from 21.95 to 24.61 ms.
Key p95 moved from 26.63 to 26.29 ms. Both observed 120 updates. Retain
the existing scheduling policy pending a repeatable joint improvement.

### Short playback retest

The virgl guest used the RTX 4070 Ti through D3D12. These observations
cover the four-second measured section at 60 fps. The strict check also
requires clean Kitty transfers and zero mpv drops including the margins.

| Kitty transfer | Observed | Gap p95 ms | mpv drops | Transfer errors | Strict |
| --- | ---: | ---: | ---: | ---: | --- |
| Stock direct, terminal width | 232/240 | 19.44 | 10 | 0 | fail |
| Stock direct, 640×360 | 240/240 | 18.89 | 0 | 0 | pass |
| Stock shared, terminal width | 240/240 | 18.49 | 0 | 1 | fail |
| Patched shared, terminal width | 240/240 | 18.47 | 0 | 0 | pass |
| Patched shared, 720p | 240/240 | 19.06 | 0 | 0 | pass |
| Patched shared, 1080p | 240/240 | 19.40 | 1 | 0 | fail |

The stock runs were isolated. The shared error was a failed shm_open.
The patched rows use the test-only mpv ownership change in `check motion`.
The stereo HDA check passed. With other QEMU tasks active, stock direct
playback reached only 220/240 at terminal width and 229/240 at 640×360.
A single successful run gives no sustained playback guarantee.

## Circular screen rows and Wayland references

On December 13, 2026 we tested local changes over 3783edb. The
[development checklist](roadmap.ja.md) tracks follow-up work. Reproduce
the guest comparison with the following command.

```sh
tests/automation/qemu/compare --term bcon foot alacritty --only listing buffered bdir mixed typing click scroll
```

Guests ran sequentially under QEMU/KVM with software rendering and a
1024×768 display. bcon ran directly on DRM (100×37). Both Wayland clients
ran under Weston (102×40). Desktop startup and compositor RSS are excluded.
The first visible marker and terminal RSS are single observations per
guest. RSS includes shared mappings and can include software GL overhead.

| Metric | bcon 1.7.1 + changes | foot 1.21.0 | Alacritty 0.15.1 |
| --- | ---: | ---: | ---: |
| Launch to PTY worker, guest clock (ms) | 75.39 | 79.78 | 192.27 |
| First marker, host clock including signaling and polling (ms) | 549.95 | 209.63 | 326.88 |
| Terminal RSS (KiB) | 129872 | 12868 | 132972 |
| ls -1 (ms) | 63.39 | 68.90 | 70.36 |
| ls with 64 KiB buffering (ms) | 28.46 | 34.84 | 46.44 |
| bdir -1 (ms) | 29.62 | 34.40 | 40.38 |
| ANSI (ms) | 8.03 | 5.98 | 15.89 |
| CJK (ms) | 3.98 | 12.28 | 18.30 |
| Emoji mix (ms) | 11.21 | 10.23 | 17.64 |
| Key to display p95 (ms) | 24.55 | 24.66 | 36.96 |
| Click to display p95 (ms) | 20.29 | 25.56 | 37.19 |
| Paced scroll updates observed | 120/120 | 120/120 | 120/120 |

Listing times are medians of 11 runs to visible completion for 10,000
files. All terminals showed intermediate rows on all 11 plain ls runs
and none on the bdir runs. ANSI, CJK and emoji timings are medians of
five 10,000-line writes through a cursor-position reply. These measure
producer and terminal processing, excluding the wait for visible output.
Input tests ran during about 3,700 lines/s of output. Refresh phase and
host scheduling affect the results. These comparisons cannot isolate the
cost of a compositor or predict physical display latency.

### Isolating the row storage change

The release-mode `bench_terminal_scroll` test feeds 4 KiB chunks into a
100×37 terminal on the host without rendering. We alternated binary order
across 40 pairs, pinned to CPU 8 with SHELL=/bin/true. Each value is the
median time for the third batch of 10,000 lines in a fresh process.

| Input | Contiguous rows (ms) | Circular rows (ms) |
| --- | ---: | ---: |
| Blank | 0.5983 | 0.3779 |
| ASCII | 0.6921 | 0.4675 |
| Japanese and ASCII | 1.3286 | 1.0320 |
| Emoji mix | 2.5015 | 2.6497 |

The emoji case regressed by 5.9% despite faster scrolling for the other
three inputs. Profile short runs and per-cell row access before attributing
the difference to a particular operation.

### Mixed runs after circular storage

The follow-up keeps one compact row borrowed while alternating between
ordinary wide text, short emoji and printable ASCII. It updates the grid
cursor and damage once for the group. Styled wide text, hyperlinks, insert
mode, image placements and unsupported sequences retain the fallback.
A fresh 40-pair comparison against the original contiguous version used
the same host benchmark protocol.

| Input | Original (ms) | Circular rows with mixed runs (ms) |
| --- | ---: | ---: |
| Blank | 0.5923 | 0.3638 |
| ASCII | 0.6684 | 0.4569 |
| Japanese and ASCII | 1.3081 | 0.9911 |
| Emoji mix | 2.4755 | 1.7653 |

This reverses the emoji regression in the parser benchmark. The comparison
changes both storage and run handling, so it cannot isolate the cost of
indexing the row deque.

A five-sample QEMU run of the emoji mix had a 4.00 ms median and a
single 80.54 ms outlier. In another guest, seven consecutive sets of
five writes in the same terminal gave medians of 12.83, 4.56, 4.43,
4.45, 4.30, 4.24 and 4.67 ms. The pooled median was 4.45 ms. The
recheck overlapped an application test and build activity. The previous
11.21 ms result is a separate run. Do not infer a display speedup or a
new ranking from these cursor replies.

### Startup stages

Run `BCON_STARTUP_TIMING=1 tests/automation/qemu/compare --term bcon --only probe --repeat 3`.
Add `--warm` to launch a second process in each guest. The table shows
cumulative medians over three guests per condition. Guest timestamps
come from one monotonic clock starting in main. The last row uses a
separate host clock and includes signaling and sampling. The warm runs
overlapped other work and followed the addition of the disabled scroll
experiment. Use these observations to prioritize profiling.

| Stage (ms) | First launch | Relaunch |
| --- | ---: | ---: |
| Main font ready | 6.79 | 5.90 |
| PTY created | 7.90 | 7.39 |
| GBM, input and fallback font workers joined | 231.36 | 79.06 |
| EGL ready | 330.96 | 99.04 |
| Initial modeset | 334.79 | 101.69 |
| First content frame begins | 390.22 | 121.66 |
| Rendering commands issued | 538.07 | 183.48 |
| Frame retired | 540.32 | 189.59 |
| Worker marker visible (host) | 576.21 | 223.32 |

Measure the overlapping workers individually before changing their
scheduling. The initial modeset accounts for little of the observed wait.

### Initial scroll buffer experiment (historical)

The first prototype enabled a second RGBA8 framebuffer allocated on
demand (3 MiB at 1024×768, excluding driver overhead). Upward scrolling
moves damage with rows, including edits between scrolls. Copying requires
a single unrotated live pane, no tab bar, images, selection, copy mode or
search, and no more than a quarter of the screen to repaint. Repaint
color symbols at their new location to avoid changes in bitmap sampling.
That prototype defaulted to one framebuffer.

The offscreen benchmark uses 37 rows of 99 ASCII characters. It compares
the last RGBA frame after 120 steps and times 100 frames after warmup,
including a full destination clear, row copy, exposed region clear,
glyph submission and GL completion. No DRM flip or host screen polling
is included. The large step deliberately bypasses the live cutoff.
Other guest tests were active during these measurements.

| Renderer | Rows per step | Full p50 (ms) | Reuse p50 (ms) | Full p95 (ms) | Reuse p95 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| llvmpipe | 1 | 3.509 | 2.069 | 3.902 | 2.362 |
| llvmpipe | 8 | 3.406 | 2.742 | 3.933 | 3.051 |
| llvmpipe | 30 | 3.660 | 4.555 | 4.142 | 4.946 |
| D3D12 RTX 4070 Ti | 1 | 0.540 | 0.488 | 0.668 | 0.590 |
| D3D12 RTX 4070 Ti | 8 | 0.523 | 0.515 | 0.686 | 0.615 |
| D3D12 RTX 4070 Ti | 30 | 0.534 | 0.603 | 0.663 | 0.770 |

Both renderers matched the reference pixels at all three step sizes.
An earlier prototype without the full destination clear saved more time
on llvmpipe. Keep margin correctness in the benchmark when optimizing
that clear. The first QEMU trial observed 101/120 paced updates with
reuse and 120/120 without it. Three subsequent cycles per configuration
observed 120/120 each. QMP polling alone cannot distinguish coalesced
frames from missed samples. The follow-up above adds guest measurements.

After repainting emoji rows, the QEMU application suite passed all 38
operations with reuse enabled. The ucs-detect screen matched the default
capture exactly, with zero width mismatches in 1,529 cases. Dynamic app
screens can vary with the clock, cursor, process list and capture timing.
The dedicated `tests/automation/qemu/check scroll` comparison matched all
five checked frames and observed 120/120 updates in each mode. Three more
cycles on the revised path also observed 120/120 each.

### Display checks

All 38 bcon guest operations passed, including composing hiragana at
column 99, converting to kanji and checking the committed text. All 33
common cases passed for bcon on both software rendering and virgl. The
six-terminal functional comparison uses bcon fixture expectations, so
differences on other clients require individual interpretation.

Against the previous virgl run, 48 captures matched exactly, eight varied
only in known dynamic areas and two live btop views were reviewed manually.
The strict pixel check flagged one change in the Mozc conversion area.
Visual review showed the caret at the start of the selected segment
instead of a trailing block. The text was intact. Keep this area unmasked.

## December 12, 2026 experiment

The before and after builds include local changes on top of 9f910b8.
The baseline SHA-256 prefix is `381c4498bdd8`. The two final measurements
use `275ef6a0067c` and `4ed7fbd8d6f5`. Only a regression test and comments
changed between the two release builds.
The before build already includes the earlier Kitty Base64 and initial
ASCII scroll optimizations. Each run starts a new QEMU/KVM guest with a
1024×768 virtual display and llvmpipe. The guest runs bcon directly on DRM.
Host file caches, scheduling and refresh phase vary between runs.

### What changed

| Area | Implementation | Check |
| --- | --- | --- |
| Sixel | Expand a palette index directly into RGBA, repeat completed scanlines, reserve stride within the existing byte cap. | Compare every pixel with and without raster dimensions, then step through previews. |
| ASCII and ANSI | Use word-sized printable runs, vectorized escape search and range dirty flags. Keep the bytewise parser for controls and rich state. | Compare with bytewise VTE, run ASCII and colored output separately. |
| Kitty graphics | Decode direct RGB chunks into a small reusable buffer. Expand complete pixels immediately and preserve partial triples across independently padded chunks. | Test split pixels, truncated data, true color stills and numbered playback frames. |
| Cell storage | Keep ASCII rows in byte form across reads, font shaping, scrolling and history navigation. Store styled runs and Unicode graphemes as ordered spans until an edit overlaps them or a reader needs cells. Skip redundant background and underline passes on eligible rows. | Exercise search, wide-cell overwrites, alternate screens, splits and highlighting. |
| Input | Return to the event loop after a 1 ms PTY budget with checks every 4 KiB. Continue to respect synchronized updates and peer fairness. A single decoder call can exceed the budget. | Measure 100 key presses and 100 clicks under scrolling load. Run the separate Sixel preview check. |
| Japanese and emoji | Derive a presentation bitmap from the Unicode data at compile time. Reuse width classification and index regular ASCII glyphs directly. | Check IME preedit, conversion and commit, width probes and actual glyph pixels. |
| GPU transfers | Keep one retired texture until the end of the current render. Only reuse an exact size match after a complete upload. | Read pixels on ID change, resize and cache invalidation. Compare real mpv frame counters on QMP. |
| Memory | Stage occupied glyph rows on the CPU and double GPU texture height as needed. Keep logical texture coordinates stable. Clear unused staging on atlas reset. | Check startup and post-output RSS and run repeated loads within one terminal. |
| Startup | Resolve supplemental font faces while probing input and GBM. Keep FreeType, EGL and the session on the main thread. | Measure PTY start separately from first visible output. |

An intermediate build dispatched libinput again immediately before drawing.
Its median key response during scrolling rose to 24.5 and 24.9 ms. We removed
that dispatch. The final build also changes how partial scroll regions reuse
plain rows. These measurements cover the combined changes.

A first compact representation covered ASCII only. It still took 25.9 to
32.8 ms for ANSI output and 36.4 to 37.0 ms for Japanese. A styled run or
a single wide character materialized the entire row. Storing exceptions
as spans keeps most lines compact as they enter history. Combining marks,
overlapping writes and reflow can fall back to the cell array. The test
`compact_rows_match_dense_cells_across_edits_and_reflow` compares both
paths. A local differential probe also compared screen, history and cursor
state at 400 checkpoints across 40,000 mixed operations.

### Results

Times below are in milliseconds. Each column is a separate guest. The
first visible marker includes host signaling and display polling.

| Measurement | Before A | Before B | After A | After B |
| --- | ---: | ---: | ---: | ---: |
| ASCII, 10,000 lines | 3.56 | 3.67 | 3.39 | 3.34 |
| ANSI, 10,000 lines | 33.08 | 35.16 | 7.62 | 12.71 |
| Japanese, 10,000 lines | 43.4 | 43.59 | 22.08 | 23.08 |
| Emoji, 10,000 lines | 38.1 | 39.61 | 17.22 | 16.11 |
| Key through 10,000 lines to visible marker | 22.12 | 22.07 | 18.7 | 18.68 |
| Key during scrolling, median | 22.73 | 23.1 | 18.78 | 19.2 |
| Key during scrolling, p95 | 28.67 | 29.06 | 19.71 | 24.67 |
| Click during scrolling, median | 23.02 | 23.12 | 13.23 | 13.46 |
| Click during scrolling, p95 | 28.78 | 28.93 | 19.36 | 19.84 |
| Idle key, median | 16.61 | 16.48 | 17.45 | 17.86 |
| Idle key, p95 | 19.43 | 17.21 | 18.2 | 18.69 |
| Scroll updates observed out of 120 | 120 | 120 | 120 | 120 |
| Launch to PTY worker | 85.51 | 73.54 | 88.6 | 74.59 |
| Launch signal to visible marker | 790.16 | 577.42 | 580.11 | 586.45 |
| Initial RSS in MiB | 146.66 | 146.71 | 144.67 | 144.46 |
| RSS after mixed workloads in MiB | 247.55 | 245.75 | 209.57 | 205.54 |

During the input tests the guest sent 3,751–3,778 lines per second.
Loaded input and Japanese text improved in both runs. Idle input took
about one millisecond longer at the median. The data do not establish
a consistent startup improvement.

The first four output workloads end at a cursor position reply. The marker
test below them includes scanout to the virtual display. On the image input
test, bcon received 30 Sixel previews per second and displayed both colors.
Key response was 18.95 ms at the median and 24.29 ms at p95.

A separate optimized Rust harness alternated the old and new Sixel decoders
on four-color synthetic patterns, checked dimensions and compared all RGBA
bytes. Nine measured iterations followed a warmup. At 1920×1080 the median
with declared size went from 35.45 to 14.30 ms. Without a header it went
from 49.10 to 13.98 ms. These times cover decoding only. The in-tree Cargo
benchmark uses the release profile and has a different absolute time.

The playback run observed 120/120 frames at 1000×562 and 30 fps, 186/240 at
1000×562 and 60 fps, and 240/240 at 640×360 and 60 fps. The four measured
seconds exclude the leader and trailer. These counts are lower bounds.
Across the combined preview and playback run, the log recorded 4 new
texture allocations for 950 image decodes. Reuse still transfers the pixel data.
The synthetic mpv test excludes audio and compressed video decoding.

The offscreen EGL test measured a median of 0.432 ms for 3,600 glyphs on
an RTX 4070 Ti through WSL D3D12 and 3.439 ms on llvmpipe. Both passed
pixel checks. These timings include GL completion and exclude KMS, PTY
traffic, layout, input and display latency.

### Comparison with desktop terminals

The same timing cases also ran sequentially in separate Wayland guests
under Weston. The desktop measurements preceded the final row changes.
The input and output tests used identical worker code. Values are ms.

| Workload | bcon A / B | kitty | WezTerm | Ghostty |
| --- | ---: | ---: | ---: | ---: |
| Key while scrolling | 18.78 / 19.20 | 41.61 | 36.98 | 64.69 |
| Click while scrolling | 13.23 / 13.46 | 41.16 | 37.13 | 63.36 |
| ASCII | 3.39 / 3.34 | 9.36 | 30.67 | 32.51 |
| ANSI | 7.62 / 12.71 | 8.73 | 39.07 | 20.33 |
| Japanese | 22.08 / 23.08 | 10.88 | 32.61 | 13.27 |
| Emoji | 17.22 / 16.11 | 7.69 | 31.08 | 32.82 |
| First visible marker | 580.11 / 586.45 | 1110.26 | 452.63 | 1076.66 |

bcon observed all 120 scroll updates in both runs. The desktop terminals
observed 81, 103 and 111 respectively. The tests include terminal-specific
renderers, layouts and history limits. They cannot isolate the cost of a
compositor. The most competitive alternatives here are kitty on mixed
text throughput and WezTerm on first visible output.

### Short repeatability check

Three `mixed small60` cycles in one terminal ended at 188.7, 189.4, 196.6 MiB RSS.
The counts of distinct frames were 240, 240, 240 out of 240.
A separate 49.6 s run repeated the same workload in a fresh guest.
It observed 240, 240, 240, 240, 229, 240, 240, 240 frames.
RSS at the end of each cycle in MiB was 188.8, 189.5, 190.5, 202.9, 203.0, 207.6, 211.9, 211.9.
These checks cannot establish long-session memory stability or guaranteed
60 fps delivery. In cycle five QMP readings jumped from frame 201 to 202
after 220.97 ms and then to 214 in 6.59 ms. Guest logs show all 2,400
decode completions including the leaders and trailers. Within each clip no
gap between decode completions exceeded 50 ms. The observations cannot
distinguish a presentation stall from delayed host sampling.

### Japanese and emoji follow-up

The next build (`b4b72aff4b78`) packs adjacent default-style double-width
BMP scalars into the same two bytes previously reserved for their columns.
The span marks where to decode them. A 27-character Japanese line needs one
span instead of 27. Complex edits still expand to regular cells. Only
complete, validated triples from selected double-width ranges can take the
bulk path. An exhaustive test checks these ranges against the single-character
width and emoji tables. Flags and ZWJ sequences now append UTF-8 slices
directly to a small string.

Run `cargo test --locked --release --bin bcon bench_terminal_scroll -- --ignored --nocapture`
for a CPU-only check. Each sample feeds 10,000 lines in 4 KiB chunks.
In one run the third batch took 11.62 → 1.54 ms for Japanese and
6.33 → 5.06 ms for emoji. The first batch, which fills history, took
19.67 → 2.99 ms and 7.97 → 6.81 ms respectively. These exclude PTY
transport and rendering.

For the guest test, run
`tests/automation/qemu/compare --term bcon kitty --only mixed cjkburst emojiburst --cycles 4`.
The table pools four cycles for each bcon build (20 cursor replies and
44 key-to-marker samples per workload). Kitty stopped after one cycle
(5 and 11 samples) on a width difference. Each sample writes
10,000 identical lines, so these numbers describe scrolling with a warm
glyph cache. All times are in milliseconds. The two bcon builds used
the same workloads. The final harness also samples memory and checks
interior rows after timing.

| Metric | bcon 4ed7fbd8d6f5 | bcon b4b72aff4b78 | kitty |
|---|---:|---:|---:|
| Japanese to cursor reply | 22.24 | 4.41 | 8.09 |
| Japanese to displayed marker | 39.05 | 23.96 | 35.23 |
| Emoji to cursor reply | 16.14 | 14.39 | 7.53 |
| Emoji to displayed marker | 27.89 | 27.15 | 40.06 |

Both final bcon captures matched the baseline pixel for pixel. In kitty,
the flag following 👩‍💻 began at column 21 instead of 19 (zero-based).
The word `output` began at 29 instead of 27. The timings include this
layout difference and different display paths. The small change in bcon
emoji display time is insufficient to establish an improvement.

The text-only cycles ended at 183.45–183.46 MiB RSS on the new build,
compared with 195.40–206.58 MiB before. A separate run of eight
`mixed small60` cycles ended at 189.36, 189.36, 200.61 and then
201.93 MiB for the five remaining cycles. Anonymous PSS increased by
11.25 MiB during the third mixed text workload and 1.33 MiB during
the fourth video. File-backed PSS stayed within 0.25 MiB. This does
not identify the allocator or establish long-term stability.

QMP saw 1,910 of 1,920 numbered frames. Including leaders and trailers,
the fifth clip had 291 decode completions instead of 300 and nine missing
visible counters. The seventh had all 300 completions and one missing
counter. The other six clips had all frames. Record mpv drop counters
alongside terminal completions to distinguish upstream losses from
presentation or sampling delays.

### Short emoji sequences and mpv drop counters

Build `00dcbf2744db` appends short, unstyled emoji sequences as a single
span. A partial scalar, ambiguous flag boundary, pending join or overlapping
edit falls back to the regular writer. The differential test compares
cells, cursor position, repeat character and pending join state against
scalar writes. With the current tables 3,816 accepted combinations matched.

In three cycles of `mixed cjkburst emojiburst play60 opostoff60 small60`,
the median time to a cursor reply after 10,000 emoji lines was 5.76 ms
(15 samples). The key-to-marker median was 24.10 ms (33 samples).
The previous text-only run gave 14.39 and 27.15 ms. The CPU-only third
batch went from 5.06 to 2.84 ms. Japanese and emoji marker captures
matched the previous build pixel for pixel.

A separate sequential run of
`tests/automation/qemu/compare --term bcon kitty --only mixed --cycles 5`
measured both terminals over 25 samples per workload. These are median
milliseconds to the cursor reply, including PTY writes and any scheduling
delays. The known emoji layout difference is still relevant. This test
does not compare screenshots or measure when the display changed.

| 10,000 lines | bcon | kitty |
|---|---:|---:|
| ANSI | 7.40 | 11.25 |
| Japanese | 4.37 | 8.56 |
| Emoji | 5.48 | 8.88 |

The three-cycle guest ran mpv 0.40.0 with the Kitty output driver. The Lua probe
reads player counters during playback and unload. The log count covers
Kitty image decode completions. Both include 60 padding frames. The QMP
column counts only the 240 numbered frames. Values are in cycle order.

| Test | mpv output drops | bcon decodes | QMP frames |
|---|---|---|---|
| 1000 px wide | 59, 59, 59 | 241, 241, 242 | 192, 192, 191 |
| 1000 px, OPOST off | 59, 60, 57 | 241, 240, 243 | 192, 191, 193 |
| 640 px wide | 0, 0, 0 | 300, 300, 300 | 229, 240, 240 |

The 1000 px case loses frames before bcon finishes decoding them.
The data cannot separate mpv processing cost from backpressure on the PTY.
Disabling output post-processing for mpv made little difference. At 640 px
the first clip had a 200.61 ms gap between observed counter changes despite
all frames reaching the decoder. The harness now reports the maximum
interval between QMP samples so future runs can identify polling stalls.

### Direct Kitty video and input under load

A PTY drain probe ran mpv in a separate 100×37 PTY inside the same
guest. With a reader that discarded the output, mpv reported zero
output drops in two runs at 1000×562. Each five-second run moved
675,893,463 bytes. This probe omits parsing and presentation and helps
identify backpressure in the complete path.

For active Kitty transfers bcon now reads up to 64 KiB per call, preserving
synchronized frame boundaries. The event loop still checks the 1 ms
deadline after each call. When a stream briefly runs dry, the reader
yields once before returning to the seat poll. Ordinary reads retain
the 4 KiB limit. Strict Base64 decoding checks the payload of continuation
chunks. The first command and any lenient fallback retain UTF-8 validation.
For images up to 4 MiB, the RGB converter reserves the remaining storage
after receiving at least 64 KiB of expanded pixels. x86-64 CPUs with SSSE3
use a byte shuffle for four pixels at a time. Other CPUs and short tails
use the scalar converter.

The main win came from avoiding a redundant refresh. mpv sends an absolute
cursor position before each frame. Repeating the same position scheduled
a presentation while the next image was still arriving. CUP and HVP now
compare the actual cursor coordinates after origin and margin handling.
The regression test reproduces this with an incomplete image transfer.

Each row below gives distinct numbered frames observed per four-second
clip at 1000×562, out of 240. All rows used the same virtual display.

| Cumulative change | Observed frames |
|---|---|
| Earlier direct transfer test (`00dcbf2744db`) | 192, 192, 191 |
| Larger reads, reservation and UTF-8 changes | 200, 201, 200 |
| SSSE3 and one retry per gap | 203, 202, 201 |
| Skip unchanged cursor refresh (`9b467e8cc86a`) | 230, 231, 232 |
| Experimental reader thread, discarded | 224, 225 |

A separate paired run used `--only kittyload play60 small60`. The
`kittyload` worker sent 59 images/s in both runs. Across 100 keys,
median/p95 key-to-marker times were 19.21/25.44 ms before and 18.98/24.66 ms
after. The small timing difference is within the expected sampling noise.
The two mpv clips delivered 193 and 240 observed frames before, 233 and
240 after. These results measure the guest and QMP sampling path.

The final build (`3001fac14d09`) includes full UTF-8 validation before
initial command dispatch and checks shared memory sizes through the owned
file descriptor. Repeating `--only play60 small60 --cycles 3` gave
230, 230 and 234 visible frames at 1000×562. mpv reported 13, 11 and 6
output drops over the five-second clips. At 640×360 all three runs
showed 240 frames and zero output drops. The 1000×562 p95 interval
between observed frames ranged from 18.50 to 19.99 ms.

After each pair of clips, process RSS was 150.3, 168.2 and 172.5 MiB.
The main heap's resident size was 31.5, 49.4 and 53.7 MiB. This accounts
for nearly the full increase. Check reuse and retention in the main heap
before attributing the growth to the GPU or inferring a leak.

In this earlier shared-memory test, bcon released the POSIX name
as soon as it owned the descriptor, before copying pixels. This narrowed the
race with a producer that reuses the name. Across three `shm60` runs,
open failures fell from 39 to 6, including padding. The final build showed
239, 237 and 240 numbered frames. Current builds validate and read the object before unlinking it. See the
[transfer settings](permissions.md) for current defaults.

### Glyph texture allocation and idle memory

LCD and emoji atlases keep a 2048×2048 logical grid. The initial texture
covers at least 64 rows. Adding glyphs past its current height triggers a
power-of-two expansion and a fresh upload of all occupied rows. Between
expansions only dirty rows need uploading. The vertex shader scales cached
coordinates using the physical texture height. The instance buffer also
starts empty and grows with submitted text.

The offscreen test compared every LCD pixel across atlas expansions and
sampled red and blue emoji on separate shelves. Both drivers passed. The
median time to draw 3,600 glyphs was 0.430 ms on the RTX 4070 Ti through
WSL D3D12 and 3.483 ms on llvmpipe. These include a blocking GL finish.
In the QEMU functional run bcon passed 33 checks. Of 59 captures compared
with the preceding build, 49 matched pixel for pixel. Differences covered
btop activity, fixture commit IDs, the LazyVim clock and Zellij session names.

In the QEMU llvmpipe guest we sampled the calibrated terminal every two
seconds for 40 seconds without starting a workload. The first and last RSS
samples in MiB were as follows.

| Build | Initial RSS | Final RSS | Final main heap huge pages |
| --- | ---: | ---: | ---: |
| Fixed textures (3001fac14d09) | 145.5 | 167.9 | 48 MiB |
| Growing textures (a5e0cf79f91b) | 129.6 | 151.7 | 46 MiB |

The guest enabled transparent huge pages (THP) in `always` mode with a
10-second scan interval. In the first run the main heap mapping stayed at
52,392 KiB while its resident portion grew from 29,312 to 52,200 KiB.
In a control launch with THP disabled for the test process, heap RSS stayed
at 29,472 KiB and process RSS stayed at 147,048 KiB. This explains the
idle increase and can also affect measurements during playback. The tests
leave the guest defaults and bcon's memory policy unchanged. Recheck with
`--term bcon --only idle --cycles 12` and compare `Heap_Size`, `Heap_Rss`
and `Heap_AnonHugePages` in `cycles.jsonl`. Driver allocations on a discrete
GPU may reside outside process RSS.

Across three pairs of mpv clips after the change, RSS reached 132.7, 150.8
and 153.2 MiB. QMP saw 188, 192 and 184 of 240 frames at 1000×562 and all
240 each time at 640×360. Throughput varied substantially across sessions.
We repeated the comparison in both orders on the same host. Each
`kittyload` worker sent 59 images/s during 100 key presses. Frame counts
come from the separate four-second numbered portions of the mpv clips.

| Order | Textures | Key median / p95 (ms) | 1000×562 | 640×360 |
| --- | --- | ---: | ---: | ---: |
| 1 | Fixed | 25.13 / 33.94 | 156 | 239 |
| 2 | Growing | 25.98 / 35.91 | 222 | 240 |
| 3 | Growing | 19.96 / 26.06 | 221 | 240 |
| 4 | Fixed | 19.55 / 26.35 | 228 | 240 |

The larger clip favored different builds in the two pairs. Key medians
increased by 0.85 and 0.41 ms with growing textures. These runs support
the memory reduction but do not establish a speed improvement.

### Launch, binary size and per-stage checks

The next build (`1d79c51e55a0`) moved symbol font discovery onto the existing
font worker. FreeType now opens the symbol face by filename and collection
index, as it already did for CJK. The release profile uses size optimization
for the logging and configuration parsers. The stripped executable went
from 6,532,968 to 6,355,360 bytes (−2.72%). The graphics and terminal code
keep the original optimization level.

Three local projects informed the experiments. Tonari Shell's launch
measurements separate prompt readiness from process creation and track
the installed binary size. Its ordinary job launcher can use posix_spawn.
bcon still needs to set up a session, controlling terminal, VT signal mask
and sometimes user credentials before exec. We retained that path. Align's
borrowed header parsing and Tonari's byte searches informed the two
literal Kitty continuation checks. They skip general action detection for
`m=1;` and `m=0;` while retaining validation of each payload. Align LLM's
GPU measurement notes informed the separate submission and completion
measurements and the decision to discard unsuccessful trials.

The release PTY benchmark used 10 warmups and 100 launches of a shell
writing a known marker. These times are cumulative from before opening
the PTY on the WSL host.

| Stage | Median (ms) | p95 (ms) |
| --- | ---: | ---: |
| PTY open and size | 0.029 | 0.051 |
| Return from spawn with child TTY setup | 0.564 | 0.801 |
| First shell output read | 0.941 | 1.233 |

The QEMU launch test includes a Python worker. The first visible marker
also includes GPU setup, display and host sampling. A cold boot trace
showed concurrent input initialization and GBM setup, then EGL setup.
The PTY child was already running during those stages.

### Video path

The first instrumented run (before the font and header changes) measured
the following medians in milliseconds on the QEMU guest. Data covers
frames with uploads. Upload time is inside render, and CPU driver calls
can include waiting for earlier GPU work. Transfer and flip intervals can
overlap. The RGB column covers the streaming converter used by direct
transfers. The shared-memory path has separate file and conversion work
outside those counters.

| Output and transfer | PTY read | Base64 | RGB | GL upload | Render | Swap | Flip |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1000×562 direct | 8.856 | 0.244 | 0.234 | 0.368 | 6.381 | 2.090 | 2.390 |
| 640×360 direct | 3.320 | 0.095 | 0.096 | 0.137 | 4.542 | 1.877 | 0.740 |
| 1000×562 shared | 0.012 | 0 | 0 | 0.227 | 5.315 | 1.950 | 0.649 |

A native framebuffer blit moved a wait into the texture upload call
(4.715 ms at 1000×562) and showed no consistent gain over drawing
the cached quad. A separate worker draining the PTY during presentation
saw 221 frames with immediate reads and 184 with cancellable polling.
The latter read ahead about 248 kB per frame. Both experiments were
removed. The input and render loop still own the complete byte stream.

The new HD cases use native-size synthetic YUV and verify the displayed
stripe width. The host reads selected rows of raw QMP captures and keeps
full screenshots as evidence. A QMP counter is a lower bound. The mpv
and bcon counts include 60 padding frames in addition to 240 numbered
frames. Results below use the final build with profiling off.

| Output and transfer | QMP seen / 240 | mpv output drops | bcon decodes / 300 | Poll p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| 640×360 direct | 240 | 0 | 300 | 5.42 |
| 1000×562 direct | 217 | 28 | 272 | 5.39 |
| 1280×720 direct | 100 | 178 | 124 | 16.23 |
| 1920×1080 direct | 53 | 234 | 67 | 16.48 |
| 1280×720 shared | 149 | 0 | 214 | 16.50 |
| 1920×1080 shared | 78 | 1 | 159 | 18.66 |

Across the two shared HD clips bcon logged 226 failed shared-memory
opens. A producer can remove a name before bcon reaches it. Leave remote
transfers disabled by default. At 1080p the sampling p95 also exceeded
one 60 Hz period. Both the decode counts and visible counters fall short
of the target. In a separate 1000×562 test with a five-second PCM track,
mpv's null audio output reported a maximum absolute clock difference of
2.85 ms across 91 samples. QMP saw 228 frames. This covers player clock
behavior only.

The 100-key Kitty transfer test sent 59 images/s with median/p95 response
of 19.63/25.40 ms. The Sixel preview sent 30 images/s with median/p95
of 19.90/25.93 ms. Both colors were present in the captured previews.

### Sequential terminal comparison

One `--bench` round ran four separate guests in sequence. bcon ran on
DRM/KMS. The Wayland applications ran after Weston was up. All used
software GL. The standard grid was 100×37 in bcon, 102×40 in kitty and
Ghostty and 100×39 in WezTerm. Each input case used 100 events and timed
the first visible response in a QMP screenshot. Figures are milliseconds
except where noted. Launch RSS is per terminal process and excludes
desktop services. This experiment cannot attribute the differences to
the window system alone.

| Measurement | bcon | kitty | WezTerm | Ghostty |
| --- | ---: | ---: | ---: | ---: |
| Time to PTY worker | 76.80 | 847.88 | 202.81 | 876.43 |
| Time to visible marker | 618.85 | 1166.62 | 423.00 | 1137.28 |
| Launch RSS (MiB) | 127.0 | 170.4 | 160.1 | 257.6 |
| Idle key median / p95 | 13.80 / 24.33 | 35.73 / 37.19 | 37.29 / 39.25 | 47.69 / 50.09 |
| Key during scroll median / p95 | 21.09 / 34.70 | 45.07 / 60.13 | 45.84 / 53.61 | 71.36 / 86.44 |
| Click during scroll median / p95 | 19.00 / 27.40 | 45.40 / 65.86 | 43.53 / 52.65 | 65.82 / 84.69 |
| Scroll updates seen out of 120 | 120 | 75 | 101 | 111 |
| ASCII, 10,000 lines to reply | 3.48 | 9.85 | 36.17 | 35.98 |
| ANSI, 10,000 lines to reply | 8.45 | 10.10 | 40.10 | 21.34 |
| Japanese, 10,000 lines to reply | 5.28 | 7.95 | 32.53 | 16.83 |
| Emoji, 10,000 lines to reply | 11.43 | 8.52 | 31.92 | 31.47 |
| Key through ASCII burst to marker | 25.08 | 37.45 | 90.04 | 60.89 |
| Key through Japanese burst to marker | 25.25 | 38.11 | 72.43 | 89.87 |
| Key through emoji burst to marker | 25.38 | 38.03 | 69.10 | 99.64 |

The emoji cell check passed in bcon and Ghostty. The kitty and WezTerm
captures differed from this fixture's expected spacing or color coverage.
Time to a cursor reply alone cannot establish equivalent rendered output.
Keep first visible output and emoji throughput as separate improvement
targets.

### Final short regression runs

The application run passed 37 cases and the cross-terminal run passed 33
bcon checks. A comparison against the preceding build found 49 identical
screens, eight differences confined to the fixture hash, editor clock or
session title, and two live btop screens inspected separately. A single
RGB channel changed by one level outside the mask fails the fixture test.

The first Ctrl-click trial pasted the prior ripgrep URI in delta. The
input driver now moves the tablet before pressing Ctrl, holds Ctrl across
both button events and releases it before paste. The URI assertions passed
in both the isolated and full reruns. Ghostty initially received split
keys before Zellij had drawn its first screen. The comparison waits
for the shell and checks the divider before entering the command. All
four Zellij runs then passed.

Three cycles of `mixed preview play60` in one guest took 46.85 seconds.
The guest sent 30 Sixel previews/s in all three. QMP saw 191, 225 and
215 numbered video frames. Process RSS ended each cycle at 163.9,
166.9 and 170.5 MiB. The main heap mapping remained 57,620 KiB and
its huge pages increased from 24 to 54 MiB. These short samples cannot
establish long-term stability.

With profiling enabled, the final release saw 120/120 numbered frames at
1000×562 and 30 fps. At the same resolution and 60 fps the direct path
showed 215/240 frames. The median main-thread read was 8.636 ms, Base64
0.233 ms and RGB expansion 0.224 ms. The isolated shared-memory run saw
239/240 frames, with 296 successful decodes and four failed opens across
all 300 padded frames. Profiling adds overhead. No speedup from the header
change alone was established.

### Repeated launch and matched video fixtures

In three fresh guest launches the PTY worker started after 82.93, 101.23
and 80.29 ms. The first visible marker appeared after 641.88, 619.58 and
649.04 ms. For three relaunches in warmed guests the corresponding values
were 35.71, 41.03 and 44.11 ms to the worker, and 203.06, 227.56 and
243.91 ms to the screen. One interrupted VM was replaced with a fresh
warmup and measurement. The isolated PTY benchmark repeated at a median
of 0.889 ms to the first shell output.

The final sequential `--term bcon kitty --only play60 small60` run
used mpv's direct Kitty output and the same source clip. The standard
guest has a 1024×768 virtual screen. Each terminal controls the dimensions
of the usable area. QMP sampled both terminals at a p95 interval below
7 ms. The table counts distinct numbered frames out of 240 and mpv
output drops over 300 frames including padding.

| Terminal | Width (px) | QMP frames | mpv output drops |
| --- | ---: | ---: | ---: |
| bcon | 1000 | 213 | 34 |
| kitty | 1020 | 40 | 249 |
| bcon | 640 | 240 | 0 |
| kitty | 640 | 38 | 175 |

Both 640 px captures showed the native-size counter and moving bar.
The virtual display, software rendering and Weston path for kitty are
part of this result. It cannot predict native GPU frame rates.

### Directory listings and the visible final screen

Run `tests/automation/qemu/compare --only listing buffered bdir` to compare
10,000 files. Each case starts a real process for every keypress. The
first sample includes a cold invocation. The guest creates the directory
before timing begins. All three commands use one filename per line,
the C locale and no color. The host compares the numeric columns against
the completed listing and verifies the visible row numbers and scrollback.
An intermediate screen can escape the sampling interval.

On the 1024×768 software display, the bcon run of `--bench` gave these
medians over 11 trials. The process and display times use separate clocks.

| Command | Guest process (ms) | Key to final listing (ms) | Runs showing partial output |
| --- | ---: | ---: | ---: |
| `ls -1` | 49.01 | 64.99 | 11/11 |
| `stdbuf -o64K ls -1` | 14.55 | 29.70 | 0/11 |
| `scripts/bdir -1` | 16.07 | 30.89 | 0/11 |

The same sequential run measured the following key-to-listing medians
in milliseconds. All four terminals showed zero intermediate listings in
11 synchronized trials. The comparison includes Weston for the desktop
clients. It cannot isolate compositor cost or predict native hardware.

| Terminal | ls | Buffered ls | bdir |
| --- | ---: | ---: | ---: |
| bcon | 64.99 | 29.70 | 30.89 |
| Kitty | 95.49 | 74.01 | 62.73 |
| WezTerm | 70.66 | 53.18 | 42.52 |
| Ghostty | 89.22 | 65.96 | 54.89 |

Buffering accounts for most of the improvement in bcon. The optional wrapper also
uses synchronized updates to hide intermediate frames. Plain buffering
exposed partial listings in two of eleven trials in an earlier run.
The wrapper leaves pipes and redirected files alone. It does not change
shell aliases or bcon's normal rendering policy. During slow directory
walks the normal 500 ms synchronized update deadline still applies.
Scrollback remains subject to its configured line limit.

In the separate continuous output cases, bcon showed 120 of 120 scroll
updates. Median and p95 response were 19.55 and 25.61 ms for keys at
3,761 rows/s, and 13.90 and 21.08 ms for clicks at 3,766 rows/s.

### Headless virgl on WSL2

`tests/automation/qemu/check virgl` runs the optional GPU checks. The guest
reported `virgl (D3D12 (NVIDIA GeForce RTX 4070 Ti))`. The host reported
the same D3D12 adapter. All 33 functional cases passed. Readback at each
SDL swap adds work to this path. It measures a virtual display and cannot
predict direct DRM input latency or physical scanout.

| mpv Kitty at 30 fps, 1000 px | Counters seen | Decoded with padding | Decode errors | Gap p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Direct | 120/120 | 150/150 | 0 | 35.76 |
| Shared memory | 120/120 | 150/150 | 0 | 35.39 |

Neither run recorded mpv output drops. Each covered four numbered seconds
with half a second of padding at each end. The shared-memory run used a
disposable guest with remote Kitty transfers enabled. A successful short
run does not resolve the name reuse race at higher load.

### Kitty video at 60 fps on virgl

This run used the same RTX 4070 Ti via Mesa D3D12. Full GL readback for
every 2048×1152 swap had added about 10 ms to the median swap stage.
The revised harness timestamps the displayed counter scanline on each
SDL swap and keeps periodic full frames for review. It reads the guest
display, with no access to the source counter through a PTY or mpv.
The earlier full-frame capture numbers have a different sampling cost.

The regular direct cases use Debian mpv 0.40.0. The shared cases below
use the separate [producer patch](../scripts/mpv-kitty-shm.patch).
Each clip has 240 numbered frames and one second of total padding.
Output drops cover the entire mpv session, including the padding.

| Transport and size | Seen / 240 | mpv output drops | Gap p95 (ms) | Complete |
| --- | ---: | ---: | ---: | --- |
| Direct 640×360 | 240 | 0 | 18.19 | yes |
| Direct 640×360 with HDA | 240 | 0 | 18.87 | yes |
| Direct 1000×562 | 231 | 9 | 19.35 | no |
| Shared 1000×562 | 240 | 0 | 18.05 | yes |
| Shared 1280×720 | 240 | 0 | 19.55 | yes |
| Shared 1920×1080, first | 240 | 1 | 19.37 | no |
| Shared 1920×1080, second | 240 | 0 | 19.26 | yes |
| Shared 1920×1080, third | 240 | 0 | 20.02 | yes |

The three 1080p samples ran in one guest. All numbered frames appeared
in order. Their maximum intervals were 29.06, 28.00 and 29.20 ms.
The direct 1000 px case had a 136.94 ms stall despite a low p95.
Use the strict check in the [automation guide](../tests/automation/README.md)
to detect this failure. These short measurements cannot establish
sustained 60 fps for every clip.

The HDA case recorded four pulses spaced exactly 48,000 audio frames
apart. Host WAV observations lagged their matching swap timestamps by
17.26, 13.42, 23.45 and 17.78 ms. The guest ALSA path and virtual HDA
device were active. There was no playback on the host speakers.

#### Frame ownership and transfer cost

The [mpv 0.40.0 Kitty output](https://github.com/mpv-player/mpv/blob/v0.40.0/video/out/vo_kitty.c)
reuses one shared-memory name. An unclaimed object can be overwritten
before the terminal opens it. The receiver cannot reconstruct those
pixels later. The optional test build uses exclusive creation with a
bounded wait for the previous name to disappear. The receiver in these
early trials unlinked the name before reading. The current implementation
[unlinks after reading](#who-removes-the-shared-memory-name). The test build
keeps zimg enabled for video conversion. It is a separate source build
and has a different feature set from the distro binary.

A follow-up on the same bcon binary compared fresh 1080p guests after
the margin correction. Stock mpv showed 234/240 counters, six failed
shared-memory opens and two mpv output drops. The test build showed
240/240 counters, zero failed opens and one output drop. Its longest
visible interval was 32.02 ms. Both failed the strict check. These two
runs demonstrate the remaining risk in the stock path. They are not
a controlled estimate of the performance effect of the patch alone.

For exact-size uncompressed RGB, bcon reads 192 KiB blocks into a scratch
buffer and expands them into the final RGBA storage. Short reads fail.
Nonzero offsets and compression use the general decoder. For raw images,
the selected pixel count must match the declared layout. One replaced buffer up to 8 MiB per pane can be retained for
reuse. A delete, registry reset or the next data transfer releases or
consumes it. When the previous page flip is pending, a complete
single-image frame can update an equal-size texture from a removed image.
The measurements above predate the fix for early uploads. PTY cleanup
removed the old IDs before the renderer looked for them. The renderer now
checks its own cache for matching storage in the same pane. The GPU test
checks that a different pane cannot claim the texture and reads back the
replacement color. Use `BCON_VIDEO_TIMING=1` to check the `preupload`
sample count separately from ordinary texture reuse.

#### Review verification on December 13

A profiled 1080p shared-memory run with stock mpv recorded 163 early
uploads in 294 upload samples including padding. All 240 numbered frames
appeared. Five shared-memory open errors and one mpv output drop failed
the strict criteria. This run confirms the early upload path executes.
Use unprofiled runs to compare speed.

The revised HDA check passed at 640×360 with all 240 counters. Left and
right pulses started together at sample frames 24000, 72000, 120000 and
168000. The observed offsets were +15.38, +11.56, +15.40 and +13.97 ms,
within the ±50 ms guest test budget.

### Shaping, interaction and short regression checks

The renderer now consumes an indexed row of glyph IDs and cell spans. The
cache key still includes every scalar and cell width. Packing each key
element into a u32 allows a bulk hash. The shaper writes the segment
directly to rustybuzz and resolves duplicate clusters in output order.
A main-font atlas hit needs one lookup. The single-segment IME path
borrows the preedit and the renderer maintains the texture byte total on
insert and removal. A matching-size preupload that transfers ownership
between image IDs leaves the total unchanged.

In a local release comparison, both shapers processed the same 600 mixed
100-column rows with the QEMU font. The old path included indexing its
output by column, as the renderer previously did. All glyph IDs, spans
and empty slots agreed. Four samples per implementation gave these ranges.

| Working set | Before per row | After per row |
| --- | ---: | ---: |
| 32 repeating rows | 738–759 ns | 196–199 ns |
| 600 rows cycling past both cache generations | 31.29–32.07 µs | 28.85–29.24 µs |

These numbers exclude atlas lookup, GL, scanout and PTY time. Run
`BCON_FONT=work/qemu/mono.ttf cargo test --release --locked --bin bcon bench_shaped_rows -- --ignored --nocapture`
for a continuing check of the current implementation. It includes a
300-row working set to exercise promotion between generations.

A press reported to an application now waits for its output to trigger a
redraw. Local selection still repaints on press and clears on release,
including when the press and release straddle a frame. History scrolling
at a boundary skips a redundant redraw. The QEMU test holds a single
cell, checks its pixels and releases it with the PTY silent.

The Rust suite passed 209 tests, plus a separate shaping run. The Python
suite passed 24. KVM and llvmpipe passed the 43 interactive cases and
two additional cases for tmux panes and a pre-encoded fastfetch Sixel logo.
Unicode 18 width checks matched all 1,529 samples. In the 33-case
functional run, 49 of 59 frames were identical to the previous baseline.
Eight differed only in masked dynamic labels. Visual review of the two
live btop frames found continuous panel edges and a clean filtered list.
The rotation check compared 19 frames for each of three rotations against
the upright guest. A rerun caught a partial prediction list during Mozc
composition. The harness now checks for the complete inline reading and an aligned
prediction window. Prior conversions can produce two or three suggestions.
Both layouts are accepted. The rotation comparison still checks every
pixel in the split-pane frames.

The offscreen tests passed with llvmpipe and D3D12 on a GeForce RTX 4070 Ti.
The virtio GPU provided no overlay or VRR-capable connector. VKMS passed
four writeback checks. Both guests exercised atomic commits, explicit
fences and PRIME. Physical trackpad response, VRR latency, panel scanout
and direct video import still require appropriate hardware and a producer.

#### Memory trial

The first baseline guest reported 129,696 KiB RSS and 124,237 KiB PSS.
RSS included 56,788 KiB of LLVM mappings, 13,224 KiB of graphics libraries,
28,152 KiB of main heap and 1,116 KiB of font mappings. The heap includes
driver allocations. A separate build tried one glibc malloc_trim call
after first submission. RSS was 127,716 versus 130,112 KiB in a fresh
control guest. The call occupied the main thread for 6.63 ms. The trial
was dropped. It did not establish a sustained memory saving.

#### Sequential guest checks

After the functional runs, two fresh-guest pairs ran in opposite orders on
KVM and llvmpipe. The first ran the full set of 11 workloads, candidate
first. The second repeated startup, listing, idle typing and clicks during
output, baseline first. The two values per cell follow pair order. Both
binaries used the same startup and key tracing. An earlier exploratory
run during development gave 60.52 and 63.36 ms for ls respectively and
was excluded from these sequential pairs because a build overlapped.

| Metric | Baseline | Candidate |
| --- | ---: | ---: |
| GNU ls, key to final listing (ms) | 56.26 / 55.63 | 54.61 / 54.12 |
| GNU ls, guest process (ms) | 38.64 / 39.08 | 37.88 / 37.92 |
| Idle key p50 (ms) | 12.71 / 12.55 | 12.77 / 12.66 |
| Idle key p95 (ms) | 13.47 / 13.23 | 13.57 / 13.78 |
| Click during output p50 (ms) | 13.83 / 13.66 | 13.61 / 13.73 |
| Click during output p95 (ms) | 14.97 / 19.76 | 19.50 / 14.86 |
| Startup to visible marker (ms) | 540.78 / 554.58 | 607.05 / 577.50 |
| Startup RSS (KiB) | 129580 / 130112 | 129856 / 130148 |

All 11 listings in each guest showed intermediate output. In the full
pair the baseline and candidate respectively took 19.12 and 18.92 ms for
the ASCII burst, 19.58 and 19.47 ms for Japanese and 19.16 and 19.31 ms
for emoji. Both showed 120 scroll updates matching a full redraw. The
candidate's key p95 during Kitty transfers rose from 14.49 to 18.82 ms.
During Sixel previews it went from 13.67 to 13.59 ms. A separate pair
repeated only the image loads in the opposite order. Kitty key p95 went
from 18.82 to 14.24 ms, Sixel from 14.03 to 13.77 ms. Both guests sent
59 Kitty images and 30 Sixel previews per second. The Kitty p95 change
reversed direction, so neither a gain nor a regression is established.
Startup was slower in both pairs. The measured reduction in CPU shaping
cost does not establish a startup, input or resident memory improvement.

The extra startup time was already present before the first frame began.
Device and font initialization completed at 224.36 / 217.23 ms on the
baseline and 281.14 / 239.90 ms on the candidate. From first frame start
to retirement, the baseline took 149.11 / 150.57 ms and the candidate
141.25 / 143.57 ms. Investigate device initialization separately before
drawing conclusions about cold launch performance. In the 1000-pixel
virgl playback guest, startup RSS was 92,224 KiB including 40,660 KiB of
LLVM mappings. This excludes the host renderer.

#### Stock mpv after the cache changes

The player was unchanged. KVM used virgl on D3D12. Each transfer group
ran in a fresh guest with video counters enabled. Strict success requires
ordered display, timing within budget, no Kitty errors and no player
drops including padding. These short samples do not establish a sustainable
frame rate.

| Transfer | Width | fps | Counters | Longest gap (ms) | Failed shm opens | Output drops | Strict |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Direct | 640 | 60 | 240/240 | 19.51 | 0 | 0 | Pass |
| Direct | 1000 | 30 | 120/120 | 37.02 | 0 | 0 | Pass |
| Direct | 1000 | 60 | 238/240 | 24.00 | 0 | 2 | Fail |
| Shared | 1000 | 30 | 120/120 | 35.95 | 0 | 0 | Pass |
| Shared | 1000 | 60 | 240/240 | 19.05 | 1 | 0 | Fail |
| Shared | 1280 | 60 | 240/240 | 26.04 | 2 | 0 | Fail |
| Shared | 1920 | 60 | 197/240 | 622.55 | 40 | 1 | Fail |

At 1920 pixels the observer itself went 622.54 ms between polls.
The longest gap was between consecutive counters 35 and 36. The logs
also show failed shared-memory opens, so the run had real transfer errors.
A fresh 1080p-only guest without video timing counters showed 232/240,
12 failed opens and one output drop. Its p95 visible interval was 20.63 ms
and the longest observer interval was 119.96 ms. Stock 1080p60 remains
unreliable in these trials. The receiver cannot recover a shared object
already overwritten or removed by the producer.

#### Who removes the shared-memory name?

A guest-only diagnostic traced libc shm_open and shm_unlink in stock mpv
0.40.0 and bcon, and mpv's Kitty notification writes to stdout. It recorded
monotonic timestamps, return codes, errno and fstat inode numbers for the
mpv Kitty name. Neither executable was rebuilt for this trace. Use these
samples for event ordering only, since instrumentation can change timing.

| Output at 60 fps | Notifications | Distinct inodes | Successful bcon unlinks | Successful mpv unlinks | bcon ENOENT |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1000 pixels | 300 | 298 | 298 | 0 | 2 |
| 1920 pixels | 299 | 296 | 296 | 0 | 3 |
| 1920 pixels, repeat | 300 | 294 | 294 | 0 | 6 |

Counts include padding. In the repeat run the last collision was isolated.
mpv notified bcon about inode 186 and reopened it at +6.21 ms. bcon
opened it at +7.69 ms, unlinked it at +7.71 ms and reached close at
+9.73 ms. mpv sent the next notification at +16.67 ms. bcon got ENOENT
at +22.51 ms. The next mpv open created inode 187.

In the first 1920-pixel run mpv published notification
6 on inode 8. After 4.85 ms mpv reopened inode 8 for the next frame.
After 6.95 ms bcon opened inode 8 for notification 6 and removed the name
at 6.98 ms. At 8.53 ms mpv published notification 7 for the now unlinked
object. bcon subsequently opened inode 9 for notification 7. With three
reuses in total, the failures surfaced on notifications 14 through 16.
This was a backlog of notifications for fewer objects. The trace does
not establish which pixels had already been overwritten.

The [Kitty transfer specification](https://sw.kovidgoyal.net/kitty/graphics-protocol/)
requires the receiver to read, unlink and close the object. In the traces
above bcon released the name immediately after validating the descriptor.
A diagnostic variant deferred bcon's unlink until just before close, after
reading the pixels. It still reproduced the collision. For example, mpv
reopened inode 68 at +5.04 ms while bcon held it. bcon removed the name at
+5.16 ms, mpv sent the next notification at +16.65 ms and bcon got ENOENT
at +16.81 ms. The delayed variant had nine reused objects and nine failed
opens at 1920 pixels and four of each at 1000 pixels. Changing unlink
order alone did not prevent the collision. These samples are too small
to compare failure rates.

bcon now follows the specified order for both the packed RGB path and
general range reads. Validation failures leave the name alone. A failed
read after validation still triggers cleanup. A producer can move the
original to another name without reducing its link count to zero.
After the read, bcon checks the link count and reopens the name to
compare device and inode with the original descriptor. It skips cleanup
if the name is missing, cannot be checked or now refers to another
object. Replacement between this check and unlink remains possible.
Reusing the same inode also remains indistinguishable from the original
transfer. The traces below predate the extra identity check.

A follow-up trace of the updated release build checked the read byte
count and the order of reads, unlink and close for each successful open.
All 142 transfers at 1000×562 and all 289 at 1920×1080 followed that
order, including padding. In these instrumented runs, mpv reused the
same inode eight and ten times respectively. The corresponding opens
failed with ENOENT eight and ten times. Per-read logging affects timing.

Without the diagnostic library, stock mpv at 1000 pixels showed 114/120
counters at 30 fps and 235/240 at 60 fps. There were eight and six failed
opens respectively. Both failed the strict check. The earlier 30 fps
pass did not reproduce with the revised order.

An unconditional retry can consume another frame under the same name.
Reliable transfer needs a distinct
object for each outstanding notification or producer-side synchronization.

### Direct drawing and input under load

A single pane can draw its first frame straight to the back buffer. The
renderer allocates a retained RGBA buffer on demand. A short prompt
with at most four occupied rows can keep using direct drawing. Expanded
rows count as occupied even when they look blank. A transition back to
partial updates repaints the entire cached frame first. Split panes
continue to share the retained frame. At 1024×768 this defers a 3 MiB
color buffer. The allocation can still occur later in a busy session.

Compact ASCII rows with no selection or search highlight use shaped
glyphs with a shared color calculation. Missing glyphs resume the usual
fallback path at the first unresolved column. Keyboard repeats use
inline storage for short strings. IME replies go directly through the
channel iterator, and decimal mouse reports use a stack buffer.

Two attempts to reduce PTY reads added a pause in the scroll reader.
Waiting after a batch took 58.70 ms for the visible listing. Waiting
after each short read cut the read count from 16,946 to 4,227 across
11 listings, but the command median rose from 40.40 to 55.38 ms and
the visible median from 55.60 to 67.59 ms. Neither wait is enabled.

A separate trial used a 400 µs quiet interval with ppoll and switched to
direct drawing when over three quarters of the rows were dirty. The
visible listing took 53.46 ms against 53.01 ms in the preceding trial.
Click p95 rose from 19.48 to 20.68 ms. The trial was dropped.

In the exploratory full run, all 120 scroll updates were observed and
the last screen matched a full redraw. Comparing before and after at
1024×768 gave identical screenshots for the final listing, its history,
ASCII and Japanese bursts, both preview colors for each image protocol,
Mozc preedit and conversion. The emoji burst differed in 24 pixels by
at most one level per RGB channel. No test tolerance was changed.

#### Repeated short runs

Use release builds, KVM and fresh guests. Run the following once per
build in each order. Add `--virgl` for the separate accelerated pair.

```sh
BCON_STARTUP_TIMING=1 BCON_LATENCY=1 BCON_LISTING_TIMING=1 \
  tests/automation/qemu/compare --term bcon --only listing latency click kittyload preview
BCON_LISTING_TIMING=1 tests/automation/qemu/compare --term foot --only listing
```

Each listing value is the median of 11 line-buffered GNU ls commands in a
directory with 10,000 files. Each input case has 100 samples. The host
times input through the first QMP capture showing the response. These
numbers include capture overhead. The render, swap and flip measurements
come from the guest. Each stage has its own median. A faster draw can
leave more time waiting for the next flip.

The llvmpipe pairs ran candidate then baseline, followed by baseline then
candidate. The two values in each cell follow pair order. The virgl
pair ran baseline first. Compare builds within a renderer. The host
capture and flip costs differ substantially between the two setups.

| Metric | llvmpipe before | llvmpipe after | virgl before | virgl after |
| --- | ---: | ---: | ---: | ---: |
| Launch to marker (ms) | 629.98 / 568.59 | 466.18 / 502.52 | 498.81 | 420.72 |
| First frame start to retirement (ms) | 155.78 / 154.3 | 88.32 / 84.23 | 109.9 | 60.27 |
| Initial RSS (KiB) | 130084 / 129744 | 125944 / 125772 | 91900 | 91708 |
| Initial PSS (KiB) | 124564 / 124218 | 120459 / 120223 | 86153 | 86242 |
| Key to visible ls (ms) | 53.69 / 53.58 | 54.25 / 53.2 | 84.17 | 84.93 |
| Guest ls duration (ms) | 37.61 / 37.73 | 38.95 / 38.16 | 55.59 | 57.19 |
| Idle key p50 (ms) | 12.55 / 12.09 | 12.49 / 12.53 | 20.66 | 20.45 |
| Idle key p95 (ms) | 13.3 / 12.69 | 13.77 / 13.29 | 23.48 | 22.9 |
| Click under output p50 (ms) | 13.56 / 13.64 | 13.59 / 13.5 | 37.19 | 37.28 |
| Click under output p95 (ms) | 19.46 / 19.07 | 19.16 / 19.54 | 41.24 | 39.53 |
| Key during Kitty p95 (ms) | 18.14 / 14.4 | 18.4 / 13.83 | 41.95 | 42.51 |
| Key during Sixel p95 (ms) | 13.79 / 13.51 | 17.25 / 13.52 | 32.73 | 34.04 |
| Guest key to PTY (ms) | 0.69 / 0.635 | 0.66 / 0.67 | 0.775 | 0.805 |
| Guest key render (ms) | 0.53 / 0.53 | 0.21 / 0.2 | 0.13 | 0.12 |
| Guest key swap (ms) | 2.02 / 2.02 | 1.465 / 1.46 | 0.17 | 0.17 |
| Guest key flip wait (ms) | 1.05 / 0.91 | 1.92 / 2.0 | 11.39 | 11.085 |
| Guest key total (ms) | 4.725 / 4.48 | 4.67 / 4.71 | 12.995 | 12.685 |

The first frame retired 67–70 ms sooner after drawing started on
llvmpipe. The startup marker includes device initialization, which varied
between runs. The llvmpipe heap and driver together still account for
substantial memory. LLVM mappings alone contributed 56,788 KiB RSS.
The historical `fbo` startup marker now precedes any retained frame
allocation.

A separate Weston/foot guest took 44.65 ms for the command and 69.26 ms
through the final QMP listing. All guests showed intermediate results
in 11/11 trials. Both llvmpipe builds beat that foot sample, with no
repeatable improvement over the baseline or result below 50 ms.

In both llvmpipe pairs faster rendering and swap left a longer wait for
the flip. Idle key and click latency showed no consistent gain. Clicks
over 16.67 ms fell from 10 and 19 to 9 and 14 per 100 during scrolling,
but p95 moved in opposite directions. For each build, 6 and 2 keys per
100 exceeded that interval during Kitty transfer. During Sixel previews
the counts rose from 1 and 0 to 11 and 2. Preview rates were 30/s and
Kitty rates were 59/s in all four runs. The counts describe host
observations including screen capture. They do not measure missed
hardware refreshes. Keep testing the tail during image transfer.

The virgl guest spent about 11 ms in flip wait for idle keys in both
builds. Initial RSS differed by 192 KiB and PSS increased by 89 KiB.
Only the startup timing showed a substantial gain in this pair.
The GPU allocations on the host are outside the guest memory figures.

An extra llvmpipe pair ran just idle keys and Sixel. Sixel p95 came to
13.78 ms before and 14.03 ms after. The candidate took 631.18 ms to
reach the marker, against 576.93 ms before. Its GBM setup finished
at 338.34 ms against 206.15 ms. Drawing the first frame still took
94.92 ms against 146.34 ms. Startup to a visible marker can regress
even when the first frame itself costs less.

#### Color glyph check

The paired figures above precede a rendering correction. The strict
application comparison found one changed pixel in the Unicode screen.
The green component at (13, 80) dropped from 209 to 208 on a scaled
emoji. Text screens with color symbols now keep using the retained
target. This reuses the scroll renderer's check for both compact and
expanded rows.

After the correction the llvmpipe run passed all 45 interaction cases,
33 functional cases and the rotation checks. Of 59 application captures,
49 matched exactly and eight changed only inside the existing dynamic
regions. Visual review of the two btop captures found intact borders
and no stale process rows after filtering. The emoji burst now matched
the original pixel for pixel, as did the other two bursts, listing,
history, Mozc preedit and conversion, scroll and full redraw. All 120
paced scroll updates were visible. Rust passed 212 tests with eight
ignored and Python passed 24. The llvmpipe, D3D12 and seat checks ran
before the color glyph correction.

The final single guest took 478.28 ms to the startup marker and
83.31 ms from first draw to retirement. RSS was 125,648 KiB and PSS
120,131 KiB. The visible listing took 54.22 ms including 38.93 ms for
the command, with intermediate output in all 11 trials. The 10,000-line
ASCII, Japanese and emoji bursts took 17.69, 18.82 and 18.80 ms.
Idle key p50/p95 was 12.64/13.30 ms and the guest key total was 4.67 ms.
Click p50/p95 under output was 13.83/14.87 ms. Key p95 was 19.49 ms
while scrolling, 18.09 ms during Kitty transfer and 13.30 ms during
Sixel previews. A single lower click p95 cannot establish a lasting
reduction in jitter.

### Image transfers, application interaction and virtual planes

The December 13 follow-up exercised a KVM guest with a 100×37 grid.
Use `tests/automation/qemu/test` for the 46 standard interactions and
`tests/automation/qemu/test --only kitty-shm` for the separate named
transfer test. Only the latter needs the guest's remote Kitty permission.
The harness creates and discards its own disk overlay.

The application checks cover the last entry and return to the top in a
61-entry Yazi directory, staging and unstaging in lazygit, filtering and
restoring the btop process list, and commands in both Zellij and tmux
panes. Continuous divider checks and empty regions catch broken lines
and stale content. The media checks exercise scaled color bars, image
order, margins, navigation and cleanup. Mozc selects two flags on the
second candidate page and commits the two regional indicators of the
Japanese flag. Run this case after the split tests because Mozc can
add the flag to later predictions.

All 46 standard interactions and 33 release functional cases passed.
Of 59 functional captures, 49 matched exactly and eight changed inside
existing dynamic regions. The two btop captures showed intact borders
and the old process list cleared after filtering. A changed line number
in rg exposed a new import above the function used by the fixture.
Moving the import into the case restored the original line number.
The application comparison masks are unchanged. The rotation suite
matched 24 captures per orientation at 90, 180 and 270 degrees against
the upright guest. As for the existing apple glyphs, individual flag
bitmaps allow one level of rounding per channel. Candidate labels and
all three video captures require exact pixels. A negative test checks
that changes between flags or outside the glyphs fail. Rust passed 212
tests with eight ignored. Python passed 30.

#### Packed RGB conversion

On x86-64 with AVX2, each pair of 12-byte RGB groups is expanded by a
single lane-local shuffle and alpha fill. The unaligned load starts four
bytes before the pair to place the group boundary at byte 16. One or
two SSSE3 groups handle the prefix and scalar code handles the end.
Other CPUs retain the earlier paths. Release size increased by 456 bytes.

A local Rust harness at size optimization level `s` alternated the two
converters over the same 1920×1080 frame. Each of three runs used four
warmups and 120 measured frames per implementation. With 3 KiB input
chunks the median went from 278–281 to 178–182 µs. With 192 KiB blocks
it went from 224–225 to 140–143 µs. This isolates conversion with the
output already allocated.

Four fresh virgl guests ran stock mpv with `BCON_VIDEO_TIMING=1` and
`--only play60 shm60`, in baseline, candidate, candidate, baseline order.
Each clip contained 240 numbered frames at a width of 1000 pixels.
The conversion stage includes reads from the shared object for SHM.

| Metric | Before | After |
| --- | ---: | ---: |
| Direct conversion median (µs) | 195 / 191 | 173 / 180 |
| Direct PTY read median (µs) | 12536 / 12498 | 12615 / 12504 |
| Direct frames observed | 235 / 234 | 233 / 234 |
| SHM conversion median (µs) | 387 / 367 | 379 / 364 |
| SHM frames observed | 234 / 235 | 238 / 232 |
| SHM open errors including padding | 10 / 7 | 5 / 10 |

The local speedup did not translate into a repeatable increase in
presented frames. In the separate recovery check the sender removed
one object before sending its name. The guest logged the expected open
failure, displayed the next image with reversed colors, unlinked both
successfully read objects and cleared the image on exit.

#### Strict playback and DRM readback

Two `tests/automation/qemu/check motion` runs bracketed the change. Both
passed the 640×360 direct cases with and without stereo audio. The
1000-pixel direct case showed 232 then 236 frames. The test-only mpv
ownership fix passed shared playback at 1000 pixels and 720p. At 1080p
both runs showed 240/240 frames with one player drop including padding.
The strict check failed both times. The production player was unchanged.

With stock mpv and shared memory, a separate pair at 720p showed
227 then 230 frames with 23 then 15 open failures including padding.
At 1080p it showed 238 then 232 with five then nine open failures.
All four clips exited normally. None passed the strict test.

The final llvmpipe guest reached the startup marker in 467.31 ms at
126,692 KiB RSS. The visible listing took 54.62 ms and all 11 samples
showed intermediate output. Idle key p50/p95 was 12.79/13.67 ms,
and click p50/p95 during scrolling was 13.89/19.62 ms. Key p95 was
14.28 ms during Kitty transfers and 13.67 ms during Sixel previews.
ASCII, Japanese and emoji bursts took 18.46, 18.08 and 18.79 ms.
All 120 paced scroll updates were observed and the final screen matched
a full redraw. These are single-guest regression checks.

Two fresh VKMS guests each passed the four original layer captures and
11 more full-frame checks with a separate producer and two PRIME buffers.
The probe cycles through direct display, video over a background, video
under a foreground strip and removal. It verifies a CPU-composed,
half-width, 180-degree fallback after a rejected scaling request. Leaving
the writeback connector active across captures produced intermittent
fence timeouts. Restoring the virtual output after each writeback resolved
the failures in both reruns. These checks validate the probe and virtual
driver. They do not enable overlay promotion in bcon or provide a
DMA-BUF transport for Kitty clients.

Both virtio and VKMS accepted a VRR test commit without advertising a
VRR-capable connector. Physical refresh behavior, power, input-to-light
latency, actual hardware planes and end-to-end DMA-BUF video remain
unverified.

### Automatic KMS image presentation

bcon checks the active CRTC, connector and planes after modesetting. The
ordinary fixed-refresh text path keeps its page flip. A native-size image
covering at least a quarter of the display can use one of three layouts.

- On an empty black canvas bcon writes the image and black margins to
  the primary plane and skips GL rendering and the EGL swap.
- For a foreground image on a text screen the terminal stays on the
  primary plane. A free XRGB overlay carries the image.
- For a background image the primary plane carries the video. An ARGB
  overlay carries the terminal with a transparent window over the picture.
  This path requires blank rows across the image and its adjacent rows.

Rotation, cropping, scaling, transparent pixels, multiple placements,
a visible text cursor, selection, IME, notifications, screenshots and
split panes keep GPU composition. A changed assignment goes through
`TEST_ONLY` before a nonblocking atomic commit. Failed promotion keeps
the previous frame visible until the complete composition is ready.
Invalid layouts are cached in a bounded list until eviction or display reset.
When supported, a sync file exported from the EGL buffer provides the input
fence and KMS returns a release fence. Normal retirement uses the flip
event. After a timeout a signaled release fence confirms completion.
Otherwise the image buffers stay locked until a recovery modeset.

The two reusable buffers belong to bcon. Each is a linear DRM buffer
exported as a DMA-BUF and mapped with CPU write synchronization. At
1024×768 the pair takes 6 MiB with a 4096-byte stride. The allocation
limit per buffer is 4096×2160 pixels, with a separate stride bound.
The CPU still copies RGBA pixels to the scanout buffer and exchanges red
and blue channels. The AVX2 implementation checks opacity in the same pass.
Stock mpv continues to use Kitty PTY or shared memory. The terminal does
not accept client-provided DMA-BUF descriptors.

VRR requires both an advertised capable connector and a writable CRTC
property accepted by the driver. bcon restores the previous property on
display reset, VT release and normal shutdown. The virtual devices have
no capable connector. The VKMS unit test injects the CRTC property after
checking this guard, then reads it back after enabling and restoring it.
Physical refresh, input-to-light latency and flicker still need a real
panel. Plane bandwidth and the combined EGL and hardware overlay result
also need hardware checks.

The QEMU `planes` case verifies two direct frames, text above the picture,
alpha fallback and deletion. The logs must show both direct scanout and
a return to GL. The VKMS run exercises bcon's actual buffer allocation,
atomic plane assignments, rejection of an invalid source rectangle,
fences and cleanup. The separate C readback probe checks composited
pixels across plane changes and a second process sharing PRIME buffers.

In a host microbenchmark (1000×562 opaque pixels, 4096-byte destination
stride, 300 copies per round), the scalar channel exchange took 314–316 µs
per frame and the AVX2 pass took 40–42 µs. This excludes DRM and video
decoding. The release binary grew by about 34 KiB.

A KVM guest with virgl on the RTX 4070 Ti ran stock mpv 0.40.0 with
1000×562 Kitty output. Two fresh guests per build sampled numbered frames
at SDL swap time. Each clip contained 240 measured frames at 60 fps.

| Transfer | Previous GL counts | Direct scanout counts | Previous gap p95 (ms) | Direct gap p95 (ms) |
| --- | --- | --- | --- | --- |
| Kitty PTY | 235, 237 | 235, 230 | 19.47, 19.01 | 19.47, 20.50 |
| Kitty shared memory | 230, 237 | 234, 236 | 20.05, 18.15 | 20.01, 19.04 |

A separate instrumented run measured median render plus submission
time of 386 → 340 µs for PTY and 388 → 301 µs for shared memory.
Median time from submission to processing the virtual flip event fell
from 11.72 to 0.18 ms and from 11.09 to 0.16 ms respectively. Virtual
flip events do not measure physical scanout. The PTY samples show
slightly fewer visible frames despite the shorter submission time.
Shared memory still saw missing names in both builds. Playback continued.
These observations do not establish smoother playback or sustained 60 fps.

Repeating the instrumented comparison on llvmpipe in reverse order
showed a larger saving in render plus submission time. The median fell
from 4045 to 412 µs for PTY and from 3174.5 to 303.5 µs for shared
memory. Display polling saw 238 → 239 and 224 → 225 frames respectively.
The shared-memory runs logged 22 and 21 missing objects. These are single
runs. The guest uses a different capture method from virgl, so compare
only within each renderer.

The interaction suite passed 47 cases. The focused `planes` rerun also
checked a subtitle in front of and behind the image and its reappearance
after deletion. Corrupting each of the eight screenshots caused the
corresponding check to fail. All four rotations passed. The 33 functional
cases passed. Against the earlier image set, 46 screenshots matched
exactly, eight differed only in allowed areas and two showed live btop
data. The strict comparator flagged three Doom Emacs screenshots. Visual
inspection found changes to the presence or order of the WK indicator
on the mode lines. The comparison masks were left unchanged.

### AArch64 NEON

On AArch64, bcon checks NEON availability before entering the vector
helpers. RGB expansion and DRM channel exchange process 16 pixels per
block. The latter checks every alpha byte before accepting a frame.
The grid skips blocks of 16 printable ASCII bytes and decodes groups
of eight ordinary double-width characters. A group containing malformed
UTF-8 or a scalar requiring special treatment stays untouched for the
existing decoder. Short tails use the same fallback. The existing
`base64-simd` dependency already dispatches to NEON for Kitty payloads.

The AArch64 Linux test build passed `cargo check`. A standalone test
binary under QEMU user emulation (Cortex-A53) checked unaligned and
truncated image buffers, channel order, alpha lanes, printable prefixes,
Japanese text, invalid UTF-8 and combining marks.

On 2026-12-13, we ran the [native ARM checks](../tests/automation/README.md#native-aarch64-linux)
at `d9522d0` in Ubuntu 24.04.5 LTS (AArch64, two vCPUs) under Parallels
on an Apple M1. The guest advertised ASIMD. With Cargo 1.94.0,
`cargo test --locked --release --bin bcon` passed 224 tests with
zero failures and 12 ignored. Coverage included the NEON wide-block
test, invalid UTF-8, printable ASCII prefixes, unaligned RGB expansion
and alpha checks in every channel-shuffle lane.

We installed the release build and restarted `bcon@tty2`. After 2,000
alternating ASCII and Japanese lines, the text sample and a 384×128
Kitty image displayed correctly with red, green and blue in order.
Stock mpv 0.37.0 played a five-second 640×360, 15 fps clip via
`--vo=kitty`. We observed changing frames and a clean return to the
shell. The renderer was virgl with KMS overlays disabled. This run
did not measure frame drops, 60 fps playback or physical GPU scanout.

#### Console playback after login

On the same Parallels guest, we tested the session helper with stock mpv
0.37.0 under a non-root login on tty2. The system service ran as root with
`security.allow_kitty_remote = true`. The [console test](../tests/automation/README.md#shared-memory-after-console-login)
confirmed that a valid RGB object was removed, while an invalid range
and an object owned by another user left the originals intact.

We looped the 640×360 clip at 15 fps with `--no-config --no-audio --vo=kitty`.
With `--vo-kitty-use-shm=yes`, all 231 logged requests decoded. Direct
transfer subsequently completed 5,146 decodes. Playback logged no warnings.
These counts do not measure presentation or dropped frames.

For each mode, 12 bcon screenshots showed the full height of the test
pattern. In separate samples taken during the same runs, `prlctl capture`
showed partial or black video in 4 of 20 shared-memory captures and 0 of
20 direct captures. Earlier direct runs also produced partial captures,
including with the previous binary. The samples were not frame-aligned.
Whether the visible window flickers remains unresolved.

#### Scroll processing with and without NEON

We compared the release test binary with a temporary build of the
same revision that returned `false` from `neon::available()`. This
disables bcon's explicit NEON helpers. Both builds retain compiler
optimizations and SIMD in dependencies.

Each of two runs paired 24 invocations of `bench_terminal_scroll` per
build, alternating which build ran first. For each invocation we averaged
the second and third batches of 10,000 lines on a 100×37 grid. The table
shows median milliseconds per batch. The benchmark excludes rendering.

| Input | Run 1 off | Run 1 on | Run 2 off | Run 2 on |
|---|---:|---:|---:|---:|
| Japanese | 0.971 | 0.743 | 0.986 | 0.763 |
| ASCII | 0.469 | 0.456 | 0.483 | 0.464 |
| ANSI | 1.488 | 1.533 | 1.469 | 1.500 |
| Mixed emoji | 1.789 | 1.859 | 1.767 | 1.891 |
| Blank | 0.372 | 0.367 | 0.374 | 0.366 |

Japanese took about 23% less time with NEON and finished faster in
47 of 48 pairs. ASCII took 3–4% less time. ANSI took 2–3% longer and
mixed emoji took 4–7% longer. These smaller differences warrant
follow-up before drawing conclusions about interactive use.

### Reusing DRM state and scanning terminal payloads

[Gamescope's layout rejection cache](https://github.com/ValveSoftware/gamescope/blob/b8aaf17081a060613f561f3ad76e214592e5b86f/src/Backends/DRMBackend.cpp#L3119-L3129)
distinguishes invalid layouts from temporary commit failures. bcon now
remembers up to eight distinct regions rejected with `EINVAL` by
`TEST_ONLY`. A modeset or VT reset discards the cache. Allocation and
submission failures have a 100 ms retry delay for the same region.
The previous implementation could disable an otherwise valid layout
until the next modeset after one busy commit.

[Smithay's framebuffer cache](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/drm/compositor/mod.rs#L396-L445)
and [partial plane updates](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/drm/compositor/mod.rs#L764-L805)
suggested two changes. Keep a lazy ARGB registration on the same GBM
object as its XRGB view. On an unchanged overlay or underlay layout,
send the framebuffer ID and applicable fences without the nine geometry
and CRTC properties. The guest checked 100 repeated requests for the
same ARGB ID, removal of both registrations on BO destruction, and
successive VKMS framebuffer changes at fixed geometry. These checks
establish reuse and correctness. They do not measure physical GPU speed.

[Smithay skips undamaged primary planes](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/drm/compositor/mod.rs#L2302-L2332)
and [Gamescope separates layers for partial composition](https://github.com/ValveSoftware/gamescope/blob/b8aaf17081a060613f561f3ad76e214592e5b86f/src/Backends/DRMBackend.cpp#L4033-L4069).
For a single eligible opaque image above or below the terminal, bcon
tracks image and terminal damage separately. If the pane, placement
and layout are unchanged and the previous flip has completed, an
image-only update keeps the terminal GBM buffer locked and submits
only the video framebuffer ID and the release fence request. This
skips the terminal draw and EGL swap. Text damage survives subsequent
image updates. Selection, IME, visible text cursors and notifications
disable promotion. A rejected update falls back to GL in the same frame.

The release VKMS test alternates redraw and reuse in blocks of eight
(16 samples per path and layout). It times a solid terminal clear,
optional transparent cutout, EGL swap, GBM lock and atomic submission
against the video-only submission. Both paths exclude video upload
and waiting for the flip. These are CPU-side timings in QEMU with
software rendering. At 1024×768 the median fell from 1744.5 to 60.5 µs
with video above the terminal and from 1896 to 58 µs with video below.
Physical GPU latency and playback FPS remain open.

Four video-only updates passed full pixel comparison via VKMS writeback.
A separate Kitty client drove the release binary on VKMS. In both
layouts, only the video framebuffer ID changed for image updates and
both IDs changed when the client also updated text. Showing the text
cursor restored single-plane composition. The pre-change binary failed
the first video-only ID check.

[kitty's terminator scan](https://github.com/kovidgoyal/kitty/blob/226b6156ed73479ea1eee03b1416101138062515/kitty/vt-parser.c#L420-L449)
motivated reusing bcon's printable ASCII scanner for OSC payloads.
Controls still pass through the existing state machine. OSC 52 consumes
only the requested fields. Clipboard replies encode directly into the
response buffer. OSC 52 and 99 use SIMD Base64 with the previous decoder
as fallback for accepted noncanonical data. In an optimized host test
alternating the two decoders, a 1 MiB Base64 input took 1272–1302 µs
before and 97–98 µs after. This measures decoding alone.

[foot's dedicated single-column Sixel path](https://codeberg.org/dnkl/foot/src/commit/9666f1ae41d897a7010664d1cd2993d088c32457/sixel.c#L1731-L1758)
suggested separating literal columns from repeated fills. bcon iterates
set bits in the literal case. Two interleaved runs of the optimized
`bench_sixel_decode` fixture with 1920×1080 undeclared raster dimensions
gave medians of 10.13–10.33 ms before and 8.87–9.05 ms after. A shared
loop for both cases took 10.42–10.62 ms and was discarded. The regression
test compares all 64 masks at three repetition counts.

### Independent terminal updates and text damage

[Smithay checks both content and plane compatibility](https://github.com/Smithay/smithay/blob/master/src/backend/drm/compositor/mod.rs#L4023-L4037).
bcon now keeps the video buffer on scanout when only the foreground
changes. The image revision and animation frame must match as well as
the pane and placement. Replacing a Kitty ID or modifying pixels in place
invalidates the revision. The old frame retains the video buffer until
the atomic commit succeeds. If both planes are unchanged, retire the PTY
frame boundary without swapping. This matters for Yazi, where an empty
synchronized update immediately after a 360×680 Sixel preview previously
triggered another texture upload and a transition to GL composition.
On VKMS the preview stayed on the overlay until navigating away and
returned on navigating back. The small 96×48 preview in the normal suite
still uses GL.

[Gamescope separates foreground composition from the base layer](https://github.com/ValveSoftware/gamescope/blob/master/src/Backends/DRMBackend.cpp#L4058-L4070).
bcon clears the video rectangle before drawing foreground glyphs. The
LCD shader already resolves RGB against the cell background, so its
covered fragments are opaque on this path. Emoji use source-over alpha.
This preserves the result of the normal GL path for independent text
above an opaque image. It cannot separate subtitles encoded in the video.
Visible text cursors, IME, selection, notifications, deep negative z-order
and unsupported layouts remain on the composited path.

The release VKMS test alternates eight-frame blocks with 16 samples per
path per layout. With text-only changes it measures the time after the
common foreground draw and lock through atomic submission. The baseline
prepares a new image buffer. Reuse keeps the current image and submits
only the terminal framebuffer and applicable fences. Both exclude flip
completion. At 1024×768 on QEMU/KVM with VKMS and llvmpipe, the median
fell from 349.5 to 55 µs for an image above text and from 378.5 to
63.5 µs for an image below text. A second run during virgl validation
measured 401.5 to 87.5 µs and 403 to 79 µs respectively. This measures
one stage of a text edit over a static image. Physical scanout and video frame rate remain separate.

A separate Kitty client replaces pixels using the same ID,
edits text, adds a Japanese and emoji subtitle, shows the cursor to force
GL, then removes the subtitle. In the 1000×500 video area the reconstructed
KMS result and GL reference matched exactly on llvmpipe. The automated
check allows one level of rounding per channel. The standalone VKMS
probe also verifies four full writebacks with a translucent foreground.

#### Editing and scrolling

[Smithay tracks the damage since each buffer was last used](https://github.com/Smithay/smithay/blob/master/src/backend/renderer/damage/mod.rs#L742-L758)
and [groups nearby changes](https://github.com/Smithay/smithay/blob/master/src/backend/renderer/damage/shaper.rs).
For a retained text pane bcon records four recent row masks. Each mask
includes the cursor and divides the grid into at most 64 horizontal
bands. The final texture copy covers up to four runs with extra space
for glyph bearings. The buffer age selects previous masks, including
the old cursor. Missing history, complex overlays, software pointers,
scroll copies and rotation use full copies. No additional framebuffer
is allocated. The row-damage regression compares cursor jumps and edits
to a complete repaint. A control build using only the latest mask
failed this test. The retained bands also passed the row-damage,
scrollback, Unicode and Yazi cases on virgl over D3D12 (RTX 4070 Ti).

The [rows benchmark](../tests/automation/qemu/rows.py) used six fresh
1024×768 QEMU/KVM guests with virtio and llvmpipe. It ran the clip
prototype, retained bands and full copy, then reversed that order.
The full-copy control already had the independent plane changes. Each
worker accepted 80 keys per case. Output images matched for every
case. The table pools recorded guest key-to-flip times from two runs
per build. The edit case logged 152–154 timings per build including
warmup. Other cases logged all 160. The endpoint is a virtual flip.

| Operation | Full copy p50 / p95 ms | Retained bands p50 / p95 ms |
| --- | ---: | ---: |
| Edit one Japanese text row | 3.65 / 4.26 | 1.88 / 2.48 |
| Edit row 3 and status on row 33 | 3.80 / 4.33 | 2.20 / 2.69 |
| Scroll one row | 3.81 / 5.08 | 3.85 / 4.39 |
| Scroll four rows | 5.26 / 5.82 | 5.22 / 5.85 |

Scrolls invalidate the full area. Their median changes were within
0.05 ms in either direction. A second experiment replaced the final textured quad with a fullscreen
triangle and integer texel fetch. Four QEMU runs in alternating order
gave 3.82–3.83 ms vs 3.76–3.80 ms for one-row scrolls and 5.12–5.19 ms
vs 5.05–5.17 ms for four rows. The original shader stays in use.

#### Driver experiments

[Gamescope sets the source and destination separately](https://github.com/ValveSoftware/gamescope/blob/master/src/Backends/DRMBackend.cpp#L2946-L2973).
VKMS accepted a 512×384 crop from (32,16) placed at (80,60) with zero
mismatched pixels. It rejected half-width scaling. The fallback writeback
passed. This demonstrates crop correctness on a virtual plane. There
is no evidence that uploading a larger source for a crop beats the
existing GL texture path, and the scaler's filtering quality remains
untested. Both remain probe-only.

[Smithay can supply damage clips to KMS](https://github.com/Smithay/smithay/blob/master/src/backend/drm/compositor/mod.rs#L3986-L4004).
The virtio primary exposed FB_DAMAGE_CLIPS. The tested VKMS planes did
not. The standalone test alternates two buffers differing only in
a 10×20 rectangle. A separate bcon prototype also included the cost of
switching from page flips to atomic submissions and constructing a
bounding rectangle over the rows of the retained text copy.
The prototype's edit p50 / p95 was 1.89 / 2.41 ms. For the status
case it was 2.22 / 2.74 ms. The kernel accepted the clips on both runs.
There was no consistent improvement over the retained bands alone,
so normal text continues to use page flips on fixed-refresh displays.

### Text uploads and scroll cache lifetime

The second source review covered seven implementations. The links identify
the revisions reviewed. Only the changes described below were prototyped.

| Source | What applies to bcon |
| --- | --- |
| [Gamescope texture pool](https://github.com/ValveSoftware/gamescope/blob/b8aaf17081a060613f561f3ad76e214592e5b86f/src/rendervulkan.cpp#L3829-L3868) and [cursor scheduling](https://github.com/ValveSoftware/gamescope/blob/b8aaf17081a060613f561f3ad76e214592e5b86f/src/steamcompmgr.cpp#L11510-L11522) | Reuse compatible idle resources. Share the scroll blit program and VAO across both targets. The hardware cursor already skips intermediate moves in a consecutive burst while preserving application events. Waiting for a content frame would add a dependency to that path. |
| [Smithay swapchain](https://github.com/Smithay/smithay/blob/385347e83565e46de0379283e0e8209a4b6bcd55/src/backend/allocator/swapchain.rs#L156-L222) | Allocate on demand and distinguish live buffers from reclaimable ones. bcon keeps one retained target and at most one spare. Existing buffer age tracking covers partial screen copies. Keep the pending flip bound and avoid a CPU wait for GPU completion in the render loop. |
| [foot scroll decisions](https://codeberg.org/dnkl/foot/src/commit/9666f1ae41d897a7010664d1cd2993d088c32457/render.c#L1345) | Include repair cost when choosing a copy. bcon already counts rows needing redraw, including color symbols, and abandons copying above a quarter of the grid. A Wayland SHM buffer rotation would require a different backing store. |
| [Ghostty row updates](https://github.com/ghostty-org/ghostty/blob/90c60853de95b1131cb560f443e429b22950bf1f/src/renderer/generic.zig#L2732) | Reuse shaping and skip clean rows. bcon already tracks changed rows and shaped runs. A second row cache would need invalidation on atlas eviction, font changes and IME edits. |
| [Windows Terminal AtlasEngine](https://github.com/microsoft/terminal/blob/8ca70c978e5d08341afb62843bb20520cf04c900/src/renderer/atlas/BackendD3D.h#L84-L102) | Pack the atlas coordinates in the glyph cache and instance stream. Keep fractional screen geometry, linear color inputs and the LCD switch at their original precision. |
| [Zutty 0.18.21 source](https://deb.debian.org/debian/pool/main/z/zutty/zutty_0.18.21.20261119+dfsg1.orig.tar.xz), `src/shader/compute.glsl` and `src/frame.cc` | Compact cell data and skip unchanged work. A full compute renderer would require GLES 3.1 and separate handling for shaped runs, color emoji and overlays. Keep the GLES 3.0 path. |
| [Zed GPUI scene replay](https://github.com/zed-industries/gpui/blob/66c3bc717f3930b216031296cecaadd5b5f78767/crates/gpui/src/scene.rs#L286) and [input-driven presentation](https://github.com/zed-industries/gpui/blob/66c3bc717f3930b216031296cecaadd5b5f78767/crates/gpui/src/window.rs#L2381) | Separate rebuilding content from presenting it. bcon already retains the rendered text and can move the hardware cursor independently. Avoid extra presents for input with no visual change. Preserve draw order for overlapping glyphs and IME decorations. |

The LCD atlas stores origins and extents in half texels. Integer boundaries
and the center of the solid texel are exact. The vertex shader normalizes
against the current texture dimensions, so growing the GPU texture leaves
cached glyphs valid. Each instance takes 56 bytes instead of 64, saving
28,800 bytes for 3,600 glyphs or 256 KiB per full 32,768-instance upload.

After 30 seconds without a scroll copy, the next idle iteration with no
pending flip releases the spare RGBA8 target and invalidates its margins.
The timeout is a bcon policy. It avoids allocating a new target between
short bursts of scrolling. This frees a 3 MiB allocation at 1024×768
(8 MiB cap). The driver may retain pages, so RSS can change by less.

Run `tests/automation/qemu/test --only scroll-cache` to exercise the idle
interval separately. The test checks the visible frame across eviction,
counts allocations on the next scroll and compares the resumed frame
against a full redraw. The surfaceless test also exercises either owner
surviving deletion of the other. On WSL D3D12 the benchmark must let the
render thread exit before terminating EGL to prevent a crash in thread
cleanup. This ordering change is local to the benchmark.

Run `cargo test --release --locked --bin bcon bench_gpu_text -- --ignored --nocapture`
with `GALLIUM_DRIVER=d3d12` or `GALLIUM_DRIVER=llvmpipe` on the WSL host.
Both builds used the same teardown fix. The table shows the two observed
run medians in microseconds, rounded, in a before/after/after/before
comparison after the QEMU runs finished. Text timings include glFinish
after each draw, with 20 warmups and 200 samples per run.

| Workload | D3D12 RTX 4070 Ti before | After | llvmpipe before | After |
| --- | --- | --- | --- | --- |
| 100 glyphs | 331, 307 | 367, 309 | 954, 972 | 974, 972 |
| 3,600 glyphs | 422, 438 | 417, 423 | 3,373, 3,394 | 3,408, 3,408 |
| Copy one row shift, 98 columns | 401, 370 | 408, 339 | 2,353, 2,381 | 2,389, 2,394 |

For 3,600 glyphs D3D12 p95 fell from 480 and 483 µs to 460 and 461 µs.
Software rendering was slightly slower at the median. Keep the smaller
uploads for their deterministic size savings. These measurements do
not establish a general latency win or measure physical KMS scanout.

The default QEMU suite passed 48 cases. Eleven captures matched the
previous build pixel for pixel, covering geometry, row edits, three
history positions, Unicode, the wide cursor, two IME preedits, Kitty and
Sixel. The virgl guest passed row damage, history, Unicode and Yazi.

### Eight GLES rendering experiments

The trials used the existing GLES 3.0 renderer. The release pbuffer
prototype drew into a 1024×768 target, warmed up six frames, measured
60 with glFinish, and compared the last two alternating frames with a
full redraw. The host used Mesa D3D12 on an RTX 4070 Ti and llvmpipe.
Times below are medians. There are no runtime tuning switches.

| Trial | Measurement and decision |
| --- | --- |
| S · Damaged columns | Replace one character in a 90-character ASCII line. Compare repainting the row, scissoring the same draw, and submitting five glyphs under the scissor. D3D12 took 342/366/360 µs in one pass and 383/355/359 µs in another. Software saved 22–28 µs with the five-glyph path. This assumes known damage and simple shaping. Keep whole-row shaping and damage to protect ligatures and overhangs. |
| S · Atlas rectangles | Add glyph IDs 32 through 400 one at a time. Time upload and completion, excluding rasterization. llvmpipe p50/p95 fell from 43.5/56.1 to 1.1/2.3 µs. D3D12 went from 322/389 to 320/362 µs. Adopt the bounding rectangle for both LCD and emoji. |
| A · Smaller GPU instances | Packing colors and the LCD mix into normalized bytes reduced the stride from 56 to 32 bytes. In the 3,600-glyph benchmark D3D12 rose from 0.43 to 2.92 ms, llvmpipe from 3.45 to 3.48 ms. Keep the original precision. |
| A · Retain static rows on the GPU | Redraw 32 rows and a changing line, reuse a resident instance buffer for the static rows, or preserve their pixels in the existing FBO. D3D12 took 400/361/361 µs and llvmpipe 2,751/2,743/872 µs. Reuse pixels and avoid a second cache of GPU commands. |
| A · Independent text and image updates | With a static 384×600 image, llvmpipe went from 2.02 to 0.87 ms and D3D12 from 379 to 333 µs. Reuse the EGL back buffer for a single isolated placement. See guest measurements below. |
| A · CPU/GPU overlap | Split 32 dense rows into two submissions. Explicitly flushing the first half before preparing the second took 690 µs versus 393 µs for a single draw on D3D12, and 3.65 versus 2.78 ms on llvmpipe. Splitting without flushing also failed to improve consistently. Keep batching. |
| B · Buffer transfer | Repeated glBufferSubData into the same preallocated VBO versus streaming fresh storage gave 386 versus 393 µs on D3D12 and 3.35 versus 2.78 ms on llvmpipe. The small differences changed on repetition. Keep glBufferData. |
| B · Font cache memory | Two 20-byte GlyphInfo prototypes derived geometry from stored extents. Both increased loaded typing p95. Retain the original 28-byte entry. |

Rectangle uploads use GL_UNPACK_ROW_LENGTH for the CPU atlas stride and
reset it to zero after the call. A single 20×20 RGB glyph in allocated
storage needs 1,200 bytes of pixel data instead of 122,880. Multiple
additions share a bounding box, which can span the full width at a shelf
boundary. Texture growth and invalidation restore all occupied shelves.
The GPU test compares partial uploads with a full restore, checks emoji
colors at a nonzero column and verifies the pixel store reset.

The first FBO prototype took 27.3 ms on the first preview edit although
its median was 2.32 ms. Seeding a separate FBO by copying the screen
made that first sample 52 ms. Both versions were dropped.

The selected path uses the current EGL back buffer directly. It requires
one visible, nonvirtual placement and one dirty row containing the cursor.
The placement, image revision, animation frame, pane, geometry, background
and edit row must have been identical on consecutive successful swaps
covering the reported buffer age. Scissor both the clear and the text draw
to that row. Unknown age, overlapping edits including a one-row guard,
dirty image data, overlays, splits, rotation, scrollback and KMS promotion
all bypass reuse. Dropping or skipping a swap breaks the history.

Run `tests/automation/qemu/test rows path/to/candidate path/to/baseline`.
The initial direct reuse prototype still used the smaller CPU glyph records.
The table shows its guest key-to-flip p50 / p95 in ms with llvmpipe on
a 1024×768 QEMU guest. Each case sends 80 keys. Seven final captures
matched the baseline pixel for pixel. These are guest timings, excluding
physical display latency.

| Workload | Before | After |
| --- | ---: | ---: |
| Edit | 2.06 / 2.85 | 2.00 / 2.48 |
| Edit and status | 2.21 / 2.69 | 2.21 / 2.74 |
| Scroll one row | 3.81 / 4.92 | 3.76 / 4.33 |
| Scroll four rows | 5.14 / 5.74 | 5.13 / 5.58 |
| Edit below preview | 7.05 / 8.55 | 1.58 / 2.09 |
| Edit through preview rows | 7.06 / 8.73 | 7.10 / 8.56 |
| Edit after deletion | 1.83 / 2.65 | 1.97 / 3.40 |

For the preview case, all 80 timings were captured in both runs. The
first edit took 7.53 ms before and 7.71 ms after. The third edit in the
candidate took 11.29 ms, the maximum, against a baseline maximum of
9.30 ms. With only 80 samples the nearest-rank p99 is the maximum.
Startup noise was larger on the initial text fixture, where the first
sample was 143.72 / 200.71 ms and only 77 / 76 timings were recorded.
The worker verified all input bytes separately. The main reproducible
gain is repeated editing on one row outside the preview.

A second release build added a conservative integer-margin guard and
factored the age check into a tested helper. With other tests competing
for the host, its preview p50/p95 was 2.30/6.75 ms versus 8.29/10.81 ms
before. All seven images matched again. The regular QEMU suite passed
48 cases. A separate negative control disabled the unpack stride in a
throwaway build. The partial LCD upload comparison failed as intended.

On virgl backed by D3D12 the four captures for edit, preview, overlap
and removal matched in both orders. A concurrent run had a preview p95
of 43.31 ms versus 15.21 ms before. Repeating with no competing guests,
candidate first, gave 12.16/14.77 ms versus 12.67/15.16 ms before.
Median render time was 0.15 ms versus 0.43 ms. The large software
renderer improvement does not translate into a similar reduction in
end-to-end GPU latency.

A fresh-guest run with that 20-byte prototype measured
53.67 to 53.96 ms for the visible listing and 30.68 to 30.53 ms for
buffered output. Flood time was 2.75 ms on both. Initial RSS changed
from 126,172 to 126,148 KiB and post-flood RSS from 150,704 to 136,620
KiB. Allocator and driver residency vary between guests. These figures do not establish a process memory saving.

The 120 Hz scroll fixture exposed a regression that a static render
benchmark missed. Using the compact record, typing p95 increased from
21.01 to 27.24 ms, then from 20.25 to 26.14 ms in the opposite order.
Storing whole-texel sizes to avoid division still gave 25.45 ms.
The rectangle-only and preview-only builds gave 21.42 and 19.98 ms.
Keep both rendering changes and drop the smaller record. The table
shows 100 key presses and clicks per workload with the original record
size restored. The worker delivered 3,764–3,773 lines/s. These host
screenshot timings include guest scheduling and capture overhead.

| Loaded input, ms | Baseline p50 / p95 / p99 | Selected p50 / p95 / p99 |
| --- | --- | --- |
| Typing | 13.96 / 20.25 / 22.02 | 14.06 / 20.46 / 21.38 |
| Click | 13.95 / 16.42 / 19.90 | 13.65 / 19.55 / 20.06 |

The click p95 remains higher in this comparison. The click median and
p99 were close. Track this separately from the isolated preview edit.

**Final release build with 28-byte records.** The release binary matched
the selected comparison executable by SHA-256. The QEMU row suite ran
baseline first alongside application checks. All seven end states matched
pixel for pixel. Treat small differences as provisional given the shared
host. The isolated row also retained all 80 timings in both guests.

| Guest key-to-flip, ms | Before p50 / p95 | Final p50 / p95 |
| --- | ---: | ---: |
| Edit | 2.40 / 5.53 | 2.33 / 2.97 |
| Edit and status | 2.63 / 3.62 | 2.62 / 3.00 |
| Scroll one row | 4.24 / 9.31 | 4.26 / 4.68 |
| Scroll four rows | 5.37 / 5.81 | 5.74 / 6.35 |
| Edit below preview | 7.33 / 8.91 | 1.97 / 4.10 |
| Edit through preview rows | 7.39 / 8.79 | 7.78 / 9.40 |
| Edit after deletion | 1.98 / 3.11 | 2.16 / 4.12 |

The first preview edit took 7.31 / 7.42 ms and the maximum took
9.61 / 11.11 ms. The final virgl run also matched all four reference
captures. Its preview render median was 0.19 ms and the full guest
key-to-flip median was 12.77 ms.

In the final run with no other guests, click p50/p95/p99 changed from
13.69/15.05/19.99 to 13.63/20.03/21.09 ms during output. The p95
increase repeated and remains unresolved. The preview path is ineligible
without an image. These comparisons cannot identify the underlying cause.
The visible listing changed from 53.64 to 48.89 ms, the ls process from
39.84 to 38.13 ms and buffered output from 30.13 to 29.56 ms. Flood
time rose from 2.56 to 2.75 ms. Initial RSS was 125,888 versus 126,364
KiB, post-flood 134,960 versus 148,324 KiB. In a concurrent run,
listing time went from 57.28 to 67.38 ms, flood from 3.22 to 3.50 ms
and post-flood RSS from 133,040 to 132,952 KiB. Do not infer a general
listing or memory win. Repeat the loaded click and flood measurements
when evaluating further work.

### Profiling the text and presentation paths

A KVM guest ran mixed ASCII, CJK, ANSI and emoji scrolls, partial edits,
a Kitty preview, 20 injected keys and a 50,000-line burst. Linux perf
recorded 11,899 user-cycle samples without loss. Weighted by event period,
74.71% was in generated code on llvmpipe, 11.70% in Gallium, 5.14% in LLVM
and 2.41% in the bcon executable including statically linked libraries.
The 585 samples in the executable are a small basis for layout decisions.
These percentages measure CPU work across threads, not input latency or
physical GPU time.

After the first frame settled, smaps showed 125,732 KiB RSS, including
56,792 KiB of LLVM, 11,936 KiB of Gallium, 27,388 KiB of heap and 9,608 KiB
of unnamed mappings. The heap includes driver allocations. RSS reached
180,552 KiB after the mixed workload. An isolated glibc trim after the
first flip saved about 2.6 MiB at startup but showed no input benefit.
Keep it off the presentation path.

#### Replaying the shaping profile

Run `tests/automation/perf-text` on a Linux host with perf and user-mode
hardware counters. Use the same font and CPU for both sides. The script
retains the symbolized test executable, benchmark logs, counters, cycle
samples and reports in the printed directory.

The first host profile attributed 16.1% to font language lookup and 9.7%
to building shaping plans. Reuse up to eight plans per shaper, keyed by
script and direction. The face and features are fixed and no language is
set. Preserve the absent script for punctuation. Cache ASCII coverage per
face and iterate compact bytes or expanded cells directly on row misses.
The regression compares glyph IDs and clusters with fresh rustybuzz plans
across cache hits, script changes and eviction.

With the QEMU mono font on the host, 15 alternating runs pinned to one
logical CPU gave these medians per 100-column mixed-language row.

| Distinct rows | Before | After |
| --- | ---: | ---: |
| 32, mostly hits | 191 ns | 204 ns |
| 300, including promotions | 5.066 µs | 1.776 µs |
| 600, mostly misses | 28.409 µs | 8.033 µs |

Splitting miss handling out of the lookup path reduced the small-set
penalty from about 28 to 13 ns per row. Keep the tradeoff for the larger
working sets. Across all three sets, five-run perf stat means for the
test process fell from 1.303 to 0.599 billion cycles, 4.393 to 2.015
billion instructions, 1.85 to 0.67 million mispredicted branches and
4.79 to 0.21 million L1 instruction cache misses. The host and guest
measure different workloads. These are not frame-rate multipliers.

#### Other short trials

- Checking evdev again just before drawing, indexing low glyph IDs directly
  and suppressing duplicate LCD uniform uploads did not establish a latency
  win. These screening runs overlapped some builds. Use isolated repeats
  before attributing any slowdown to a particular change.
- Marking rarely used CLI and drawing functions cold and preventing inlining
  reduced main from 213,680 to 198,324 bytes but raised its stack reservation
  from 66,328 to 71,256 bytes. Moving the ASCII atlas table onto the heap
  saved about one stack page while adding a heap allocation.
- A guest-trained Rust PGO build shrank the stripped executable from
  6,565,296 to 6,386,320 bytes. BOLT with sampled cycles, ext-tsp, hfsort+
  and cold splitting produced 12,996,472 bytes. First flip completion
  was 403, 511 and 642 ms for control, PGO and BOLT in one cold run each.
  Loaded typing p95 was 20.25, 22.71 and 32.77 ms. PGO improved buffered
  output from 29.68 to 26.65 ms but ordinary listings went from 53.88 to
  55.58 ms. These profiles do not justify changing the release process.
- Reserving one span when a long full-width run first appears reduced RSS
  growth for 10,000 Japanese lines from 3,508 to 2,408 KiB. Across 25
  alternating trials, first-batch CJK parsing improved from 2.06 to 1.53 ms.
  The same binaries took 3.75 and 4.40 ms for the mixed emoji workload and
  0.75 and 0.81 ms for the second CJK batch. Even limiting the change to
  runs of eight wide characters did not give consistent wins. Keep the
  existing allocation policy.

#### Final guest checks

Two pairs used fresh KVM guests with llvmpipe. The first ran the control
first and the second ran it last. Values in each cell follow pair order.
QMP latency includes scheduling and capture overhead. Treat the pairs as
regression checks, not a prediction of hardware latency.

| Metric | Before | After |
| --- | ---: | ---: |
| First flip, ms | 455.32 / 481.85 | 491.81 / 511.75 |
| Typing during output p50, ms | 14.32 / 14.04 | 14.34 / 14.07 |
| Typing during output p95, ms | 20.36 / 20.58 | 21.04 / 20.6 |
| Click during output p50, ms | 14.18 / 14.03 | 14.23 / 13.91 |
| Click during output p95, ms | 15.59 / 14.84 | 18.99 / 15.02 |
| Listing, ms | 54.68 / 55.21 | 54.7 / 54.67 |
| Buffered output, ms | 30.52 / 30.86 | 25.23 / 25.83 |
| 10,000 lines to cursor reply, ms | 3.02 / 3.28 | 3.0 / 3.12 |
| Initial RSS, KiB | 126304 / 126164 | 125976 / 126416 |
| RSS after flood, KiB | 135796 / 147532 | 150936 / 146192 |

Buffered output finished 16–17% sooner in both pairs. The first flip
took 30–37 ms longer in both pairs. Median key latency barely moved.
Click p95 rose 3.40 ms in the first pair and 0.18 ms in the second.
Post-flood RSS changed in opposite directions. Keep the shaping savings
and track startup and input tails separately.

All 48 guest scenarios passed and all 1,529 Unicode width checks matched.
Of 232 paired PNGs, 204 matched exactly, including geometry, edited rows,
history, Unicode, bottom-edge preedit, Kitty, Sixel and editor scenes.
Differences included live btop data, timestamps, session names, Git state
and a different intermediate scroll position during the virtual touchpad
gesture. Both runs returned to the same bottom view. Physical touchpad
and GPU latency remain unmeasured.

### Reusing shaped text and static previews

Use `tests/automation/perf-text` with the QEMU mono font. The baseline
already cached rustybuzz plans. The first trial used foldhash for bounded
maps with full key equality, stored shaped rows separately and moved
promoted rows between generations. The second also cached the output of
isolated, supported, single-width runs up to 32 cells long. The cache
holds at most 256 runs per shaper. A different column only shifts the
cluster offset. Font and feature changes require a new shaper.

Host medians per mixed 100-column row from 15 alternating runs on one
logical CPU follow. The last two rows are process-wide means over seven
separate perf stat runs including all three working sets.

| Workload | Control | Row lookup and ownership | Plus segment reuse |
| --- | ---: | ---: | ---: |
| 32 rows | 205 ns | 139 ns | 135 ns |
| 300 rows | 1.769 µs | 1.487 µs | 0.534 µs |
| 600 rows | 8.139 µs | 7.895 µs | 2.098 µs |
| Instructions | 2.015 billion | 1.642 billion | 1.116 billion |
| Branch misses | 661,891 | 618,368 | 509,441 |

These rows contain repeated words. Unique, long segments do not get
the same benefit. With three fonts, the cached output matched fresh
shaping across 650 changing rows per font, including hits, eviction,
ligatures, wide fallback and right-to-left text.

#### Screening results

The trials below used separate binaries. Some screenings overlapped
compilation or functional tests. Use the numbers to select candidates,
not to rank drivers or attribute a slowdown.

- Moving LCD brightness adjustment to the vertex shader gave 3.47 versus
  3.40 ms for a full text grid on llvmpipe and 446 versus 422 µs on
  D3D12. Comparing a shadow copy of instance bytes to skip identical
  uploads helped one D3D12 run but increased llvmpipe time and memory.
  Keep the existing shader and streaming uploads.
- Checking four SSSE3 lanes together helped some warm CJK batches but
  added work for mixed runs. Swapping rows in place and rotating a full
  history queue did not improve all workloads. Keep the existing decoder
  and eviction policy. The new row cache does reuse map and vector
  capacity when generations rotate.
- Starting the PTY relay after two short reads with smaller chunks gave
  58.77 ms for a 10,000-file listing. A 6 ms batching deadline gave
  55.87 ms. Both showed intermediate frames on all 11 repetitions.
  Neither reached the 50 ms target. A 350 µs PTY budget did not reliably
  reduce key or click latency. Replacing the IME wake socket with an
  eventfd gave a median key send of 0.84 versus 0.79 ms.
- Starting GBM earlier and delaying curly underline resources did not
  establish a faster first flip. Size optimization reduced the stripped
  binary from 6,567,184 to 5,769,384 bytes. PGO trained on typing, clicks,
  listings, output bursts and Neovim produced 6,373,552 bytes. Neither
  demonstrated an overall latency win. The selected binary was 6,567,152
  bytes. No performance settings or release changes were added.
- VKMS passed both Rust tests, independent text and image updates,
  subtitles, cursor fallback and the Yazi preview check. WSL exposed
  vgem, so the D3D12 renderer measurements do not include physical DRM
  scanout. VRR, native plane filtering, physical input latency and
  end-to-end DMA-BUF video remain hardware or producer dependent.

#### Multiple static previews

The EGL reuse key now includes up to 16 ordered placements, each with
its revision, animation frame and screen row. The first entry stays
inline. Any dirty image, changed placement, edit in an image or guard
row, or unreliable back-buffer history prevents reuse of stale pixels.
Larger sets use the full repaint path.

`tests/automation/qemu/test rows` injected 80 keys per case on KVM
with llvmpipe. Both binaries consumed all keys. Every final frame was
pixel-identical to the control. The added scene checks both images
before deletion and the underlying display after deleting them.
Times below run from guest input to page flip, in ms.

| Edit | Control p50 / p95 | Updated p50 / p95 |
| --- | ---: | ---: |
| One line | 1.90 / 2.54 | 1.83 / 2.53 |
| Distant status | 2.21 / 2.75 | 2.26 / 2.80 |
| Scroll one line | 3.76 / 4.45 | 3.74 / 4.34 |
| Scroll four lines | 5.20 / 5.73 | 5.12 / 5.73 |
| Below one preview | 1.82 / 2.53 | 1.54 / 2.02 |
| Overlap | 7.15 / 8.58 | 7.16 / 8.65 |
| Below two previews | 7.16 / 8.93 | 1.55 / 2.01 |
| After deletion | 1.84 / 2.23 | 1.81 / 3.63 |

The improvement applies to repeated edits below the previews. A first
edit still needs to populate buffer history. The first single-preview
edit took 7.98 ms on the updated build. Post-deletion p95 rose in this
pair even though both medians were similar.

The full guest run passed 48 scenarios and 1,529 Unicode width checks.
Of 232 screenshots, 203 matched the preceding build exactly. Differences
included clocks, Git state, changing activity in btop, editor notifications,
cursor phase, multiplexer session names and the intermediate position of
a simulated touchpad gesture.

#### Four-terminal goal check

Sequential KVM screenings used 100 columns by 37 rows, 1024×768 pixels
and the same primary font. The updated binary ran before the control.
Times are milliseconds. Reply tests stop at the cursor report. Visible
bursts include the final displayed marker. Both use 10,000 lines. The
listing contains 10,000 files. A dash indicates missing or incorrect
output. Compare only complete rows against the fastest peer. A negative
percentage means bcon finished sooner. These samples are preliminary.

| Metric | Control | Updated | foot | Alacritty | Rio | Change vs fastest peer |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First visible frame | 483.71 | 499.28 | 198.15 | 335.07 | 659.85 | +152.0% |
| Key during output p95 | 20.55 | 20.56 | 30.48 | 27.95 | 60.77 | -26.4% |
| Click during output p95 | 14.91 | 15.24 | 35.98 | 33.14 | 63.09 | -54.0% |
| Listing | 49.86 | 54.93 | 62.1 | 68.05 | 89.76 | -11.5% |
| Buffered listing | 30.59 | 25.27 | 35.62 | 47.69 | — | — |
| ASCII reply | 2.78 | 3.07 | 5.41 | 14.75 | 11.45 | -43.3% |
| ANSI reply | 4.23 | 3.79 | 5.51 | 17.8 | 17.89 | -31.2% |
| CJK reply | 3.97 | 3.4 | 12.38 | 18.08 | 23.04 | -72.5% |
| Emoji reply | 3.99 | 3.63 | 9.95 | 17.43 | 29.76 | -63.5% |
| ASCII visible | 19.89 | 19.53 | 24.44 | 43.2 | 38.03 | -20.1% |
| CJK visible | 20.16 | 20.05 | 42.0 | 37.86 | — | — |
| Emoji visible | 19.78 | 19.89 | 30.64 | — | — | — |
| Initial RSS (KiB) | 126252 | 126196 | 12924 | 132960 | 119824 | — |
| Initial PSS (KiB) | 120710 | 120624 | 6845 | 95015 | 85880 | — |

The 30% target was reached in this sweep for click p95 and the four
cursor-reply workloads. Click p95, CJK and emoji replies also cleared
50%. The key p95 and visible ASCII targets remain open. The normal
listing still exceeded 50 ms. The guest RSS figures omit separate
compositor processes. The control and updated runs used llvmpipe.
Rio used software Vulkan. Rio's buffered listing did not reach the
prompt, so burst tests used a separate guest. Rio's CJK and emoji
visible frames and Alacritty's emoji frames failed image validation.
A cursor reply alone does not establish correct output. The supplementary
Rio Kitty input run was interrupted and is excluded. The first control
run ended during measurement, so the table uses a fresh complete run.

A separate listing-only run in reverse order took 55.06 ms on the
control and 53.72 ms on the updated binary. Intermediate frames were
visible on 11/11 and 11/11 runs respectively. In the main pair,
key p95 during Sixel transfer rose from 14.62 to 18.46 ms and during
Kitty transfer changed from 14.55 to 14.52 ms. Post-flood RSS was
151,016 versus 150,608 KiB. Keep tracking Sixel tail latency and cold
startup. The faster shaper did not speed up every whole-screen test.

### Pre-merge review

A regression test reproduced a producer renaming a still-linked shared
memory object and publishing its next frame at the previous name. The
old cleanup deleted the replacement. The identity check now preserves
it. A second lookup has a cost and cannot close the final race between
checking and unlinking. The earlier playback benchmarks predate this fix.

After the fix, 223 Rust tests, two additional font-cache tests and
48 Python tests passed. KVM passed all 48 default scenarios plus the
Kitty shared memory recovery and scroll-cache checks. All 1,529 Unicode
width probes matched. Of 232 frames compared with the preceding build,
202 matched exactly, including Kitty, Sixel, Yazi, history and the
bottom-edge preedit. That review only checked the AArch64 build.
[Native Parallels testing](#aarch64-neon) followed after merge.

### Ongoing checks and deferred work

- Repeat first-frame, normal listing and tail-latency measurements in
  alternating order. Investigate Sixel input and the first edits after
  removing previews. Keep the 50 ms listing and 30% relative targets
  separate. Compare private memory on the same backend.
- Repeat stock mpv shared-memory tests after the cleanup identity check.
  Track same-inode reuse, missing objects and producer timing separately.

- Keep key and click p95, throughput, visible updates and RSS together
  when running `tests/automation/qemu/check` after changes.
- Run the deferred long session with editing, splits, IME cancellation,
  preview churn and video. Record RSS, heap huge pages and open descriptors
  after warmup and at regular intervals. Investigate sustained growth, stale pixels, lost
  input and flip timeouts before claiming stability.
- Keep direct terminal-size 60 fps and stock mpv shared-memory
  ownership as separate follow-ups. Run `tests/automation/qemu/check motion`
  on an idle host and repeat strict playback with fresh guests. Check all
  240 counters, gaps, elapsed time, player drops including padding and Kitty
  errors. Report stock and patched players separately.
- Repeat on native DRM hardware
  with a real GPU. Check physical trackpads, display scanout and audible
  sync separately from the QEMU input and player clock tests.

## Windows Terminal rendering experiments

2026-12-19. Follow-up to the [Windows Terminal source review](windows-terminal.ja.md).
These are isolated bcon experiments on WSL with Mesa GLES, D3D12 on an
NVIDIA GeForce RTX 4070 Ti and llvmpipe (LLVM 19.1.7, 256 bits).
The test used a temporary release build of the surfaceless `bench_gpu_text`
harness with the existing instanced LCD renderer. No Windows Terminal
process, KMS presentation or input timing was involved.

Each cell below gives p50 / p95 in microseconds, taking the median of
each percentile across three runs per driver. Each run discarded 20 warmup
frames and timed 100 frames from CPU preparation through `glFinish`.
Both paths produced identical final RGBA readbacks for each pair.

| Workload | D3D12 | llvmpipe |
|---|---:|---:|
| Background, 32 rectangles | 321 / 351 | 1493 / 1650 |
| Background, texture, runs of 128 cells | 328 / 369 | 1099 / 1222 |
| Background, 512 rectangles | 322 / 350 | 1930 / 2115 |
| Background, texture, runs of 8 cells | 329 / 367 | 1109 / 1242 |
| Background, 4096 rectangles | 411 / 436 | 3884 / 4028 |
| Background, texture, runs of 1 cell | 338 / 371 | 1090 / 1254 |
| Static image and 31 text rows, repaint all | 360 / 403 | 1972 / 2248 |
| Same content, repaint only the last row | 331 / 397 | 874 / 966 |

**Background experiment.** Cover 1024×768 with 128×32 cells of 8×24
pixels. Alternate solid red and green by run, row and frame parity.
Compare one `push_rect` per run against populating a 16 KiB RGBA8 array,
uploading it via `glTexSubImage2D`, then drawing one full-screen triangle
using integer cell coordinates and `texelFetch`. The latter incurred a
small cost on D3D12 at 32 and 512 rectangles. The dense case saved
about 73 µs on D3D12 and 2.79 ms on llvmpipe. This measured opaque
backgrounds alone. It omits selection, color conversion for arbitrary
colors, glyph drawing and the cost of switching between the two paths.
Keep existing batching for ordinary text. Before adding a shader, measure
how often real TUI frames exceed 512 **merged** rectangles and how many
of those frames require a complete repaint.

**Independent damage.** In a retained FBO draw one resident opaque
384×600 RGBA image at the origin and 31 rows of 50 ASCII glyphs at
x=400, spaced by 24 pixels. Move the last row horizontally by one pixel
on alternate frames. The partial path clears and repaints only the
1024×24 strip starting at y=720 after the initial frame. Verify that
the image is present in readback. The improvement includes avoiding 30
rows of static text. Previously measured isolated-image reuse still
applies. The next useful experiment is a conservative extension to
multiple stationary placements with disjoint dirty rows. First rule out
texture changes, movement, deletion, scaling, scroll, virtual placements,
overhanging ink, transparent overlaps and invalid frame history. The
present experiment cannot establish correctness in those cases.

**Atlas capacity.** Use Noto Sans CJK Regular TTC face 0, grayscale,
light hinting and the normal ASCII preload. Insert distinct characters
from U+4E00 in order into the 2048² logical atlas until the first
packing failure. Upload, finish, recycle and repeat. Both passes on both
drivers gave the same counts.

| Font size in pixels | 16 | 24 | 32 | 48 |
|---|---:|---:|---:|---:|
| CJK glyphs before full | 9893 | 5357 | 3307 | 1610 |

Recycling recovers capacity after historical churn. It cannot fit a
single frame that itself needs more distinct glyphs than the atlas can
hold. Counts depend on the font and packing order. They do not establish
a missing glyph on a typical screen. Keep the current size and measure
a real repeated overflow before introducing extra pages or intermediate
draws. The texture and image prototypes were confined to the experiment.

### Dense backgrounds and multiline preview edits

2026-12-19. Two changes from the experiments above are now in the renderer.

* With stationary images, EGL buffer reuse accepts consecutive dirty
  rows that include the cursor. A gap could hide an image, so it ends
  reuse. The edit range, placement order, revisions and geometry must
  match throughout the buffer age interval. A one-row guard on either
  side must also be free of images. Multiline edits redraw both guards
  and replay ink from their neighbours under a scissor. Single-line
  preview edits retain the original one-row scissor.
* On llvmpipe a full opaque grid can use one RGBA8 texel per cell and
  a nearest-neighbour framebuffer blit. The threshold is 2,048 merged
  rectangles and at least half as many rectangles as cells. The
  original rectangle batch remains available until the copy succeeds.
  Incomplete coverage, fractional geometry, rotation, low contrast,
  curly underlines, selection, split views, images and partial updates
  use the normal text path. The extra texture and framebuffer are allocated on demand.
  The glyph atlas size is unchanged.

Run `cargo test --release --locked --bin bcon bench_gpu_text -- --ignored --nocapture`
with `GALLIUM_DRIVER=llvmpipe` or `GALLIUM_DRIVER=d3d12`. The benchmark
enables the candidate on both drivers. It includes constructing the
rectangle batch, validating geometry, packing colors, upload and
`glFinish`. The 32- and 512-rectangle cases exercise the ordinary
path. The test compares full RGBA readbacks and checks incomplete grids,
nonzero margins and a retained target with text over the background.

One release run on the same WSL drivers as above gave these p50 / p95
times in microseconds for the background alone. The tests overlapped
guest automation. The D3D12 median increased at 2,048 runs and decreased
slightly at 4,096, so the production switch stays off on that driver.

| Renderer | Merged rectangles | Instanced | Adaptive |
|---|---:|---:|---:|
| llvmpipe | 512 | 1988 / 2350 | 1981 / 2228 |
| llvmpipe | 2048 | 2867 / 3181 | 1068 / 1220 |
| llvmpipe | 4096 | 3982 / 4295 | 1065 / 1211 |
| D3D12 | 512 | 344 / 396 | 351 / 410 |
| D3D12 | 2048 | 356 / 442 | 390 / 449 |
| D3D12 | 4096 | 413 / 495 | 397 / 452 |

The extended `tests/automation/qemu/test rows` ran 80 keys per case on
1024×768 KVM guests with llvmpipe. All 12 final screenshots matched
571c38d pixel for pixel. The two new cases recorded all 80 timings in
each build. Times are guest key-to-flip p50 / p95 in milliseconds.

| Scene | 571c38d | Updated |
|---|---:|---:|
| Three adjacent rows below two Kitty previews | 7.49 / 8.79 | 2.32 / 3.29 |
| Full grid of alternating ANSI backgrounds | 8.04 / 9.10 | 4.30 / 5.39 |
| One row below two previews | 2.09 / 2.44 | 1.62 / 2.30 |
| Edit overlapping a preview | 7.70 / 9.12 | 6.78 / 7.35 |
| After deletion | 2.29 / 2.81 | 2.00 / 3.20 |

These single runs overlapped the guest suite and the control also
overlapped a release build. Even unchanged paths varied, including a
higher p95 after deletion. Treat the magnitudes as estimates. In the
two new cases guest process CPU time over 80 keys fell from 1,670 to
390 ms and from 1,690 to 680 ms respectively. Physical display latency
and the frequency of dense grids in everyday workloads remain unmeasured.
