# Interactive console performance

The target is a console where an editor, an AI coding client, image previews
and background jobs can share the same seat. Measure the visible response
during work and preserve the contents of every frame that the protocol
requires us to present. The [automation guide](../tests/automation/README.md)
describes the fixtures and measurement boundaries.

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

For the separate opt-in shared-memory test, bcon releases the POSIX name
as soon as it owns the descriptor, before copying pixels. This narrows the
race with a producer that reuses the name. Across three `shm60` runs,
open failures fell from 39 to 6, including padding. The final build showed
239, 237 and 240 numbered frames. The remaining race and default remote
transfer policy are unchanged.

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
bounded wait for the previous name to disappear. bcon opens and unlinks
the name before reading from the pinned descriptor. The test build
keeps zimg enabled for video conversion. It is a separate source build
and has a different feature set from the distro binary.

A follow-up on the same bcon binary compared fresh 1080p guests after
the margin correction. Stock mpv showed 234/240 counters, six failed
shared-memory opens and two mpv output drops. The test build showed
240/240 counters, zero failed opens and one output drop. Its longest
visible interval was 32.02 ms. Both failed the strict check. These two
runs demonstrate the remaining risk in the stock path. They are not
a controlled estimate of the performance effect of the patch alone.

For exact-size uncompressed RGB, bcon reads 48 KiB blocks into a scratch
buffer and expands them into the final RGBA storage. Short reads fail.
Range requests, compression and mismatched sizes follow the general
decoder. One replaced buffer up to 8 MiB per pane can be retained for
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

### Ongoing checks and deferred work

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
