# Text rendering experiments

Keep sharp small type, legible Japanese and faithful colors without slowing
typing, scrolling or startup. Evaluate appearance separately from shader cost.

1. Compare the current bright-background multiplier, no multiplier, and
   a curve that preserves both endpoints. Keep LCD suppression, linear
   compositing, foreground opacity and video handling fixed. Check solid
   rectangles as well as text. Compare a softer contrast cutoff separately.
2. With the preferred curve fixed, compare pow, a normalized polynomial
   and a linearly sampled 256-entry R16F table for gamma and contrast.
   Use the active interval between the clipping thresholds. Keep sRGB
   conversion separate. Compare custom settings against the reference.
   Only keep a faster path if measurements justify the complexity.
3. Test common horizontal offsets for wide CJK fallback glyphs using half
   the difference between two cells and the face's normal full-width advance.
   Preserve punctuation placement, combining sequences, emoji and PTY geometry.
   Evaluate baseline and scale separately using representative ideographs.
4. Split shaping runs and key caches by style before preferring real bold,
   italic and bold italic faces. Validate family, collection index, cell
   metrics and glyph support. Keep synthetic fallback and measure first use.
5. Compare hinting and LCD filters by size, luminance-aware weight correction
   and underline exclusion independently.

## Combined VT results (2026-12-23)

Compare the initial renderer at cdf305c with ef9f3c6 on KVM and llvmpipe.
Run `tests/automation/qemu/test rows --mixed-styles A B B A` and repeat
in reverse order with release binaries. The median of four edit p50s
changed from 1.94 to 1.92 ms. The median edit p95 rose from 4.05 to
4.29 ms and the one-row scroll p95 from 4.27 to 4.40 ms. The ranges
overlapped. Keep the visual fixes and repeat the latency measurements
on physical hardware. The [trial log](text-plan/progress.ja.md#統合版の評価)
includes ranges, first-use timing and memory.

## Straight box lines (2026-12-23)

Use the same integer stroke positions for all 109 straight box characters
in the text and cursor passes. Use the requested OSC 66 width for stroke
length and the regular cell width for the gap between double strokes.
The font previously changed the weight or
position of an arm at a join. The four arms specify light, heavy, double
or absent. For a double corner, join the inner and outer rails separately.
At a mixed corner, extend the single stroke to the far rail. At a through
double line, stop the single stroke at the near rail to preserve the gap.
Checking edge profiles alone missed disconnected mixed corners, so the
tests also check four-way pixel connectivity.

Keep dashes, diagonal lines and arcs separate. A fixed inter-dash gap
helped small vertical lines, but a five-pixel cell cannot show four distinct
dashes with a gap between each pair of adjacent cells. The progress bar
trial checked glyph names because the last six characters in the tested
private-use range were spinner frames.

## Eighth blocks (2026-12-23)

Use one rounded boundary for opposite pieces. For instance, at a width of
10 pixels, independently rounding both widths upward makes the 7/8 and
1/8 strips cover 11 pixels in total. The shared boundary gives 9 and 1.
Keep each interior boundary at least one pixel from either edge when
the dimension is at least two pixels. Without this constraint a four-pixel
cell loses the right eighth. Use the same rectangles under a block cursor.
The tests cover dimensions 2 through 512 and compare 19 glyphs against
guest pixels on both backgrounds. Quadrants, shades and braille are unchanged.

## Sextant blocks (2026-12-23)

Draw U+1FB00 through U+1FB3B as two columns and three rows, skipping
the four masks already represented by space, left half, right half and
full block. Round shared edges once and emit at most three rectangles.
Use the same geometry under the block cursor and exclude these characters
from ligature runs. The old path showed missing-glyph boxes on the guest.
At 12, 16 and 20 px, all 64 masks matched the independent Unicode name
reference on both backgrounds in `tests/automation/qemu/text_review.py`.
Diagonal wedges and private-use progress bars remain separate trials.

## Shaping and color probes (2026-12-23)

The synthetic one-to-many substitution exposed a lost base glyph. Keep
that prototype separate until tested on real affected fonts. Styled
JetBrains Mono arrows joined, but the separate components of `!==` were
easier to distinguish at 12 px. In Monaspace Neon the preferred arrow
and equality variants differed. Leave feature selection unchanged.
Cascadia Code returned to identical pixels at weight 400 after weight
500 with fresh atlases. Neither a global weight change nor a one-pixel
CJK baseline adjustment consistently improved both backgrounds.
HarfRust and rustybuzz agreed on glyph positions and clusters across
60 samples, including 14 with missing glyphs. This comparison provides
no reason to change the production dependency.

| Stage | Representation in the tested path |
|---|---|
| Grayscale glyph atlas | R8 coverage |
| Text and UI colors | Encoded RGB values in the shader output |
| Emoji atlas | Premultiplied color, sRGB texture decoded on sampling |
| Emoji fragment output | Encoded RGB, linear alpha |
| Terminal framebuffer and presentation | RGBA8 with encoded values, blit to ARGB8888 |

In llvmpipe, changing only the framebuffer to SRGB8_ALPHA8 moved a
half-alpha white disc on black from 128 to 188, but also changed an
opaque gray from 128 to 187. Keep RGBA8 until all shader outputs and
presentation agree. Dual-source blending reduced LCD fringes over
stripes when the supplied background was wrong. Physical RGB order,
transparency and video still need testing. For 4× enlargement, rerasterizing
at 64 px preserved the strokes of 鬱 better than scaling a 16 px raster.

## Atlas pressure (2026-12-23)

Fill each 2048-square atlas with distinct CJK or emoji entries. At test
sizes 16, 24 and 48, the 4 MiB text atlas admitted 9974, 5357 and 1610
entries. The 16 MiB color atlas admitted 3600, 1681 and 400. These are
fixture sizes, independent of the terminal's configured font size. After
overflow, recycling restored all four ideographs and four emoji. Run
`recycled_atlases_match_a_fresh_frame` with the ignored GPU tests to
exercise two rebuilds on smaller textures. This does not cover a single
visible frame whose working set exceeds the atlas capacity.

## Color emoji fallback (2026-12-23)

Try the specified face first. Look for a complete color glyph in the
remaining candidates before falling back to individual components.
After the standard paths, try known families and then color faces in
fontconfig's emoji preference order. Keep faces with overlapping character
sets because they may supply different ligatures.
Retain the results, including failed loads. Key the atlas by face and
glyph ID and invalidate sequence choices when changing strike size.

For the visual test, remove only the woman + ZWJ + laptop ligature
from the GSUB table of Noto Color Emoji. Set that file as the preferred
font in the guest and leave the complete Noto installation in place.
Compare `👩‍💻x 👩x 💻x 👩🏽‍💻x 👨‍💻x 🇯🇵x 1️⃣x` on white and black.
The old fallback lost the laptop. Putting two tiny images side by side
made the laptop look like a blue dash at 12px. Using the complete glyph
from the second font matched the full-font control pixel for pixel at
12, 16 and 20px, including cursor, edit and restored frames.

In two release ABBA rounds on the host, the first missing ligature took
0.49 ms median including opening the fallback, up from 0.22 ms for just
the first component. With full Noto the same glyph took 0.24 ms in both
versions. Ten cached samples occupied ten slots and used one face with
full Noto. Repeated lookups averaged 35–37 ns across those samples.
The KVM mixed-edit p95 ranges overlapped (2.31–2.71 ms before and
2.33–2.70 ms after). The first mixed edit took 9.39–9.91 ms before
and 10.01–10.73 ms after. These timings include llvmpipe rendering.
The edit, mixed-style and scroll captures matched across all four runs.

## White backgrounds and decorations (2026-12-23)

Use `BCON_TEST_TEXT_DIR` with the [GPU benchmark](../tests/automation/README.md#offscreen-gpu-timing)
for matching R8 and horizontal LCD sheets. The default R8 output on
llvmpipe was 151, 149 and 106 for masks 95, 96 and 128 on white. Reducing
the compensation to 85% produced 163, 162 and 125. The thin horizontal
strokes of 警 looked weaker at small sizes. Reducing compensation near
dense strokes or only in the midtones showed no clear advantage at native
size. Enabling FreeType outline darkening also made dense characters heavier
on black. Keep the existing defaults. These were framebuffer comparisons,
without a physical subpixel panel.

The generated shapes bypassed the normal strike pass. Block and Powerline
backgrounds also covered an earlier overline. Both now reach the strike
pass and paint their overlines after their backgrounds. Single, double,
curly and colored underlines used a separate pass and matched the baseline.
The [VT fixture](../tests/automation/README.md#text-and-separator-review)
checks strike and overline continuity, inverse and hidden text, and edit
restoration at 16px. At 20px a separate comparison found the same two
one-level differences on a curly underline in both builds after restoring
an unrelated row.

KVM with llvmpipe at 1024×768, release `rows --mixed-styles`, two runs per
version in baseline, candidate, candidate, baseline order. Values are the
ranges of the two runs. All three workloads produced identical final PNGs.

| Operation | Baseline median / p95 (ms) | Candidate median / p95 (ms) |
|---|---|---|
| Single edit | 1.93–1.95 / 4.76–4.83 | 1.90–1.96 / 3.86–4.26 |
| Mixed styles | 1.80–1.94 / 2.30–2.75 | 1.865–1.89 / 2.36–2.57 |
| Scroll one row | 3.74–3.755 / 4.31–4.45 | 3.655–3.725 / 4.18–4.19 |

First mixed edits took 9.25–10.03 ms and 8.89–9.09 ms respectively.
After scrolling, process RSS was 127072–128908 KiB and 127228–127456 KiB.
The comparison checks for regressions and does not establish a speedup.

## Review procedure

Run the release GPU benchmark with BCON_TEST_TEXT_PNG pointing to a PNG
path to capture a native-size sample after timing. It needs work/qemu/mono.ttf
and Debian fonts-noto-cjk. The sample uses fixed LCD mixing values and
unshaped text. Also check actual terminal views including selections, ANSI
backgrounds, ligatures, icons, IME, graphics and split panes before release.

Shuffle unlabeled views, judge at 100% scale before enlargement and allow
ties. Record preferences separately for thin strokes, counters, punctuation,
weight, fringing and comfortable reading. Ask human readers to compare
on physical RGB/BGR panels and grayscale displays. Distinguish screenshot
review from human observations. Check 12–24 px, light and dark themes,
Nord, Dracula and Solarized. Reject clipping and broken stroke connections.

Compare release builds in alternating order on llvmpipe and D3D12, then
check QEMU and physical Linux. Record medians and spread for sparse and
dense text, 4K scrolling, first frame, first input, CPU and RSS.

## Bright background trial, 2026-12-16

Base d90e5b1. With a the post-contrast, post-LCD-mix coverage per channel
and Y the linear background luminance, compare:

- Original `a * (1 - 0.05 * Y)`
- Candidate `a - 0.1 * Y * a * (1 - a)`
- Control `a`

The candidate agrees with the original at a = 0.5 and on pure black.
It preserves a = 0 and a = 1 going into this step. Earlier contrast
clipping and non-default settings remain separate questions.

On the llvmpipe GLES readback the opaque black rule on white went from
RGB (63,63,63) to (0,0,0). All pure black background rows were unchanged.
Candidate and control differed by at most 5 levels per channel across the
sheet. Candidate readbacks on llvmpipe and WSL D3D12 differed by at most 2.

In a randomized screenshot review by the assistant, the original looked
washed out on white. Both alternatives made vertical strokes clearer.
There was no convincing visual winner between them. The dense strokes of
鬱 at 12 px still looked crowded. No human study or panel evaluation yet.
Keep the curve for further comparison to retain the existing midpoint.

Release bench_gpu_text on WSL, five ABBA cycles per driver, 10 runs per
version. Median and interquartile range of per-run p50 in microseconds
(20 warm-up frames and 200 measured frames, black background ASCII,
including clear and glFinish). Only the two glyph timings were collected
in each repeated run. WSL D3D12 reports NVIDIA GeForce RTX 4070 Ti.

| Renderer | Glyphs | Original | Curve |
|---|---:|---:|---:|
| llvmpipe | 100 | 941 (937–953) | 955 (947–959) |
| llvmpipe | 3600 | 3414 (3404–3419) | 3417 (3401–3427) |
| D3D12 | 100 | 327 (321–332) | 332 (326–336) |
| D3D12 | 3600 | 429 (428–430) | 428 (426–429) |

No demonstrated speedup. Recheck the small increase for 100 glyphs on
both drivers alongside the no-multiplier control and actual input latency.
The solid black readback assertion passed on both drivers. Cargo tests
passed (326, 14 ignored), as did all 50 QEMU/KVM cases on llvmpipe.

## Placement, hinting and curve trials

For the selected CJK fallback, center a full em in two cells at glyph
cache insertion, capped by the space left by the actual advance. Apply
the same offset across regular, styled and phased paths. Keep bearings
relative to the em, including punctuation. Only wide characters in the
selected Japanese and Han ranges qualify. The primary face, symbols,
dynamic fallbacks, cell dimensions and advance stay unchanged.

With the QEMU DejaVuSansM Nerd Font Mono and Noto Sans CJK JP, the shifts
were +1, +2 and +2 pixels at 12, 16 and 20 px. In A日B語C, the gap on
each side of 日 looked more even to the assistant. The production atlas
capture matched the intended placement pixel for pixel on the sample sheet.
Check additional fonts, combining sequences, italic overhang and odd gaps
on physical panels before final adoption.

The assistant compared shuffled screenshots of all six combinations of
light, normal and disabled hinting with default and light LCD filters.
Default filtering with light or normal hinting looked balanced at 16 px.
Keep the current defaults. Replacing the clipped contrast with
`x + 0.3*x*(1-x)*(2*x-1)`, where x is gamma-adjusted coverage, made
edges appear too heavy on dark backgrounds. Reject this variant.

For the default gamma and contrast only, normalize coverage to [0,1]
between 0.09311329 and 0.94304187. Compare a quartic approximation
`t + t*(1-t)*(-0.20237651 + t*(0.16588892 - 0.08244079*t))` and
a 256-entry R16F table with linear interpolation to the pow reference.
Both stayed within one 8-bit channel level across 259,200 pixels on
llvmpipe. The quartic changed 2,219 pixels and the table changed 1,031.
On WSL D3D12 the maximum was also one level (2,219 and 2,076 changed
pixels respectively). These comparisons predate the placement change.

Release medians in microseconds for 10 runs per variant. Each cycle ran
pow, polynomial, table, table, polynomial, pow. The benchmark sampled
100 and 3,600 ASCII glyphs as above. The first D3D12 series overlapped
other tests so the table uses a fresh isolated run.

| Renderer | Glyphs | pow | Quartic | LUT |
|---|---:|---:|---:|---:|
| llvmpipe | 100 | 954 | 950 | 971 |
| llvmpipe | 3600 | 3431 | 3340 | 3589 |
| WSL D3D12 | 100 | 330 | 331 | 333 |
| WSL D3D12 | 3600 | 426 | 429 | 427 |

Keep pow. The quartic saved 2.7% in dense software drawing but did not
improve D3D12. The table slowed dense software drawing by 4.6%.
The experimental shader variants were removed. The placement trial passed
all 50 QEMU/KVM cases on llvmpipe. After bounding the shift for larger
advances the captured sheet was identical and 327 Rust tests passed
(14 ignored).

## Native styles and vertical alignment

Try the main face's family with Fontconfig weight and slant on the first
uncached styled character supported by that face. Check the selected
collection index, FreeType family and actual bold/italic flags, compare
the advances of M, i and 0, then verify the requested glyph fits a single
cell. Cache positive and negative face results by style until resize.
Keep the existing synthetic path for missing or incompatible glyphs and
fallback fonts. Styled cells still use character lookup. Treat them as
spaces in the regular-face shaping input and cache key so a ligature
cannot span a style boundary. No glyph IDs cross faces.

The assistant compared randomized GLES screenshots at 12, 16 and 20 px.
JetBrainsMono Nerd Font and DejaVu Sans Mono both looked better with real
styles, especially the f and a in italic and counters in bold. Real italics
use the configured LCD mode, while synthetic italics use grayscale.
Evaluate color fringing and overhang on physical panels. The QEMU mono
file with no installed sibling produced the same pixels as forced synthesis.
The test used a private Fontconfig configuration pointing at the existing
JetBrainsMono Nerd Font files. No system font configuration was changed.

For JetBrainsMono with Noto Sans CJK JP the six samples were unchanged,
up one pixel, down one pixel, two pixels smaller, two pixels larger and
two pixels larger with a one-pixel downward shift. The current size and
baseline looked most consistent across sizes. Enlarging crowded the line
and shrinking made the Japanese too light. Keep the horizontal placement
change and avoid a global scale or baseline shift.

Release timing on WSL, 10 fresh processes per regular face, warm filesystem
and initialized Fontconfig. Median elapsed time in microseconds for the first
12 px style lookup, face load and compatibility check. The total is the
median of each run's sum. This excludes rasterizing the requested glyph,
drawing, startup and presentation.

| Family | Bold | Italic | Bold italic | All three |
|---|---:|---:|---:|---:|
| JetBrainsMono Nerd Font | 505 | 416 | 397 | 1340 |
| DejaVu Sans Mono | 462 | 362 | 355 | 1221 |
| QEMU mono, missing styles | 378 | 283 | 266 | 942 |

Earlier cold debug samples reached 3.9 ms per style with the private
configuration. Verify cold first use, memory and italic overhang on hardware.
327 Rust tests passed, 16 ignored by default. Four opt-in style and shaping
tests passed, including the two new cases. The llvmpipe GPU bench and
50 QEMU/KVM cases passed, with zero width mismatches in 1,529 checks.
JetBrainsMono native style capture also passed on WSL D3D12.

## Next experiments: glyph overlap and cell boundaries

1. Reproduce the loss of italic strokes with isolated glyphs and adjacent
   pairs. Start by skipping fragments with zero final mask coverage. Compare
   black, white, selected and inverse backgrounds, retained redraw and video.
   Check both sparse and dense release benchmarks. Preserve solid rules.
2. Investigate pixels where both glyphs contribute. Compare a mask union
   for a run with a shared color against dual-source blending and a portable
   fallback. Preserve linear-light LCD compositing. Do not require a GL
   extension. See [Alacritty](https://github.com/alacritty/alacritty/blob/master/alacritty/src/renderer/text/gles2.rs#L368-L389).
3. Compare partial selection, cursor and color boundaries for italic
   overhang and multi-cell ligatures. Study [Windows Terminal](https://github.com/microsoft/terminal/blob/main/src/renderer/atlas/BackendD3D.cpp#L1530-L1541),
   [xterm.js](https://github.com/xtermjs/xterm.js/blob/master/addons/addon-webgl/src/GlyphRenderer.ts#L236-L248)
   and [foot](https://codeberg.org/dnkl/foot/src/commit/9666f1ae41d897a7010664d1cd2993d088c32457/render.c#L3461).
   Compare edited and fresh frames near pane edges and across scrolling.
4. Check Nerd Font sizing and Powerline joins in LazyVim, yazi, Starship
   and tmux. Compare box drawing in btop and underline clearance in Emacs.
   Revisit small Japanese text at 12–14 px. Use native-size shuffled views
   followed by magnification. Keep human panel feedback separate.

### Zero-coverage trial

The LCD pass overwrites the destination with an already composited color.
An empty sample from the next glyph could replace ink with its background.
Discard samples whose largest channel is zero after contrast and stem
adjustment. The later grayscale mix and endpoint correction preserve zero.
The existing background pass remains responsible for clearing cells.

On WSL, render the same code sample in white italic on black at 12, 16
and 20 px. Compare the GLES readbacks with isolated FreeType glyphs
at their actual positions. Count preceding pixels with max RGB > 100
replaced by black where the next glyph contributes zero. The CPU model
matched both drivers within one level per channel in the italic rows.

| Font | Before (12 / 16 / 20 px) | After |
|---|---:|---:|
| JetBrainsMono Nerd Font Italic | 24 / 0 / 0 | 0 / 0 / 0 |
| DejaVu Sans Mono Oblique | 19 / 4 / 1 | 0 / 0 / 0 |

Counts were identical on llvmpipe and D3D12. In shuffled code samples,
the assistant slightly preferred the repaired small light-on-dark text.
At 16 px and on white the difference was hard to judge at native size.
No human panel study. Keep the change for stroke integrity.

A second sample including TM, aX, &X and W% still shows attenuation where
**both** masks have ink. At 12 px the max channel was over 100 levels
below the stronger isolated stroke in six JetBrains and four DejaVu
pixels. This is a diagnostic against isolated strokes, not a blending
reference. Compare same-color coverage union separately.

Release medians (microseconds, ten runs per version per driver, five ABBA
cycles, black background ASCII, 200 timed frames after 20 warm-ups).

| Renderer | Glyphs | Before (IQR) | After (IQR) |
|---|---:|---:|---:|
| llvmpipe | 100 | 951 (941–958) | 950 (941–977) |
| llvmpipe | 3600 | 3421 (3410–3430) | 3398 (3382–3408) |
| WSL D3D12 | 100 | 329 (327–336) | 327 (315–339) |
| WSL D3D12 | 3600 | 428 (419–430) | 426 (424–433) |

No material throughput change observed. Check physical and tile-based
GPUs separately. The new mixed-background regression failed before the
change and passed on both renderers with normal and video flushes.
The Rust suite passed 327 tests (16 ignored). All 50 QEMU/KVM cases passed on llvmpipe, including row damage, wide cursor, IME, VT and video.

### Partial overlap and Nerd Font trial, 2026-12-17

In a temporary GLES shader, pass the preceding glyph's atlas position,
relative offset and dimensions when consecutive same-color rectangles
overlap. Sample both corrected LCD masks. Compare componentwise maximum
and union (a + b − ab) with the zero-coverage fix. This covers adjacent
pairs only. Using the second italic sample above on llvmpipe and WSL
D3D12, both variants reduced the count of pixels over 100 levels below
the stronger isolated stroke from 19 to zero across the two fonts and
three sizes. The assistant could barely distinguish the shuffled samples
at native resolution. The maximum variant stayed within one level of
the componentwise maximum. Union brightened some overlaps further.

The instance grew from 56 to 68 bytes. Release ASCII benchmark,
median microseconds over ten runs each, alternating ABBA as above.
Only the maximum variant was timed. The last D3D12 runs overlapped
a test build. Treat this as screening.

| Renderer | Glyphs | Zero-coverage fix | Additional max |
|---|---:|---:|---:|
| llvmpipe | 100 | 941 | 943 |
| llvmpipe | 3600 | 3395 | 3488 |
| WSL D3D12 | 100 | 332 | 355 |
| WSL D3D12 | 3600 | 426 | 1257 |

Reject the extra per-instance data and second mask lookup on the common
path. Retain the zero-coverage fix. If revisited, restrict the work to
known overlapping pairs and compare against a cached combined mask.

For JetBrainsMono Nerd Font at 16 px a terminal icon reached x=18 in
a 10 px cell. In shuffled 12, 16 and 20 px sheets, the assistant preferred
retaining the large symbol before a blank and fitting it beside text.
Always fitting made spaced icons too small. The QEMU mono font produced
identical samples with all three policies.

Keep the conditional variant for regular single-character, single-cell
private-use icons from the main or symbol face. Allow one adjacent plain
space with matching background and no selection or search boundary.
Otherwise re-rasterize oversized outlines proportionally with FreeType,
keep their vertical center and cache the fitted variant until atlas reset.
The width check allows for LCD filter padding. Styled and multi-codepoint
icons and dynamic fallback faces remain outside this trial. This is a
private-use range heuristic, not a font family check.

In a disposable KVM guest with JetBrainsMono Nerd Font, typing x in the
blank beside the icon changed only the icon and the edited cell. Restoring
the space restored the original pixels. All 50 QEMU cases, 328 Rust tests
(16 ignored), and both llvmpipe and D3D12 GPU tests passed.

### Box drawing, Powerline and underlines, 2026-12-17

Compared QEMU/KVM console captures with Mesa llvmpipe and DejaVu Sans
Mono Nerd Font Mono at 12, 16 and 20 px (7×16, 10×20 and 12×25 cells).
These are the assistant's observations at native image size. Physical LCD
panels and human preference have not been tested.

At 16 px replacing ╭ with ┌ changed zero pixels in the old fixture.
The straight arms filled the bend. Compute coverage from the distance to
a quarter circle and its tangent rays, using the actual stroke center
and the cell background after highlighting. In the new build the same
edit changed a 5×5 bounding box and restoring ╭ restored the original
pixels. The 12 and 20 px edits also round-tripped. The bend remains
subtle at 12 px. In LazyVim the cyan command box now has visibly rounded
corners with clean joins and enough clearance around the text.

Reflect pixel centers about the full raster width for left-facing
Powerline glyphs. Count unequal pixels after reflecting one cell in
each pair, using white separators on a dark background.

| Pair | Before, 16 px | After, 12 / 16 / 20 px |
|---|---:|---:|
| U+E0B0 / U+E0B2 | 34 | 0 / 0 / 0 |
| U+E0B1 / U+E0B3 | 0 | 0 / 0 / 0 |
| U+E0B4 / U+E0B6 | 52 | 0 / 0 / 0 |
| U+E0B5 / U+E0B7 | 60 | 0 / 0 / 0 |

Keep continuous underlines at the existing position. A 16 px ASCII
trial skipped the span of mask samples above 48/255 on the line or one
row above it, with one pixel of padding on either side. The gaps made
consecutive descenders in "gypqj" look like a dotted decoration and
fragmented the double underline. Moving the lines down one pixel gave
"Typography" more air at 16 px but placed the last stroke flush with
a contrasting next row, particularly distracting below italic text.
Neither trial is enabled. The ordinary Emacs fixture does not exercise
enough underlined text to judge clearance by itself.

At 16 px btop's rounded outer frames were easy to follow through the
dense panels. In yazi the selected row ends looked balanced, although
the tiny image-file icon was still hard to identify. Starship was
pixel-identical in this theme. In tmux the only differences were in
the clock. Treat changing counters and clocks separately from geometry.
All 50 QEMU cases passed, with zero width mismatches in 1,529 checks.
Rust tests passed (329, with 16 ignored). No frame-time claim for this
change. Next check small Japanese text at 12–14 px and boundaries of
partially selected italic runs.

### Small Japanese text, 2026-12-17

Compared shuffled GLES readbacks at 12, 13 and 14 px, then reviewed
QEMU/KVM VT captures at native size. The guest used DejaVu Sans Mono
Nerd Font Mono plus Noto Sans CJK JP on llvmpipe. Additional GLES sheets
paired JetBrains Mono with Noto Sans CJK JP and the guest mono font
with Noto Serif CJK JP. These are the assistant's visual judgments.
No physical subpixel layout or human preference was measured.

- Compared light, normal, disabled and forced auto hinting and the light
  LCD filter. Normal and light hinting gave identical pixels with this
  Noto Sans sample. Forced auto hinting made small kana look undersized.
  None of these settings consistently improved the mixed lines.
- Adding one pixel to both axes of the fallback helped 認識 and 構築
  at 13 px. In the 14 px terminal the enlarged bold text crowded nearby
  rows and dominated adjacent Latin text. Horizontal expansion alone
  helped isolated kanji at 12 px but changed kana proportions. Vertical
  expansion alone left narrow counters. Keep the original sizes.
- On white backgrounds compare edge coefficients −0.10, +0.35, +0.65
  and +0.95. The assistant preferred +0.65. Fine horizontal lines were
  easier to follow in 編集 and the loops in ぬ and め remained distinct.
  The strongest variant looked heavy. At 12 px dense 鬱 remains hard
  to resolve. Prefer 14 px when clarity outweighs information density.

Keep the curve `a + k * Y * a * (1 - a)` after the LCD mix, with linear
background luminance Y. Use k = 0.65 through 14 px, interpolate to 0.275
at 15 px, and keep −0.10 from 16 px. Send k with the existing contrast
uniform using the current atlas size. This also affects Latin text and
light text on colored backgrounds. Pure black backgrounds have Y = 0.
The change preserves coverage endpoints and uses no extra texture lookup.
The strongest tested evidence is for 12–14 px. Sizes below 12 px inherit
the same setting and need further panel review.

Measured the first six rows of each guest color block over 60 columns.
For each pixel with initial sRGB luma between 32 and 241, average
0.2126 R + 0.7152 G + 0.0722 B before and after at the same coordinates.
Lower means darker on white. This measures weight, not legibility.

| Size | Cell | White edge samples | Mean before | Mean after |
|---|---|---:|---:|---:|
| 12 px | 7×16 | 10,845 | 158.6 | 130.2 |
| 13 px | 8×18 | 12,060 | 148.8 | 122.7 |
| 14 px | 8×18 | 13,414 | 139.7 | 115.4 |

The largest per-channel change on #282c34 was 1 of 255. On #61afef it
was 11. Editing 確 to 議 and back restored the original pixels in the
checked region. The final builds matched the k = 0.65 trial images.

Release draw timings in microseconds on WSL. Five ABBA cycles per
renderer, 10 processes per version. Median [Q1, Q3] of each process's
p50 over 200 frames after 20 warmups. Each row repeated 表示設定編集警告構築
six times in 13 px Noto Sans CJK JP, black on white, with LCD mix 0.75.
The 1024×768 pbuffer timing includes clear, cached glyph submission,
draw and glFinish. It excludes first rasterization, KMS and scanout.

| Renderer | Glyphs | Before | After |
|---|---:|---:|---:|
| llvmpipe | 60 | 939 [933, 942] | 944 [935, 949] |
| llvmpipe | 2,160 | 2581 [2562, 2589] | 2572 [2568, 2578] |
| WSL D3D12 RTX 4070 Ti | 60 | 331 [320, 333] | 328 [323, 333] |
| WSL D3D12 RTX 4070 Ti | 2,160 | 395 [388, 401] | 395 [388, 398] |

All four median differences were under 1% with overlapping intervals.
No speedup claimed. Test physical RGB and BGR panels, custom gamma and
stem darkening, and colored selections before generalizing.

Additional QEMU checks used a true black background, white and a dark
blue-gray theme. The first seven rows on black matched pixel for pixel
at 10, 11 and 15 px. On white, 10 and 11 px kana were easier to follow
but complex kanji remained difficult. At 16 and 20 px the entire frames
were identical to the pre-trial build. The GPU regression test feeds
a fixed mask through 16 → 12 → 14 → 15 → 16 px atlas resizes and checks
solid black, blank white, intermediate tone ordering and restoration.
It passed on llvmpipe and D3D12. The standard GLES sheet differed by at
most two 8-bit channel levels across those backends.

Rust tests passed (330, 16 ignored). The full QEMU/KVM suite passed
all 50 cases, including 1,529 Unicode width checks with no mismatches.

### Partial selection and block cursors, 2026-12-17

JetBrainsMono Nerd Font uses contextual substitutions for operators.
For `->` the second glyph extends left into the first cell. Painting
the whole glyph against its owner's background changed pixels outside
a selection. Redrawing the raw character under a block cursor turned
the tip of the arrow back into a greater-than sign, the middle of
`===` into two lines, and italic f into upright f.

Use the existing background runs to mark rows with changes. On those
rows and search hits, split single unscaled LCD glyphs from one-cell
sources at destination background changes. Advance the atlas origin by
two half texels per pixel, keep the original foreground and recompute
LCD suppression against the destination. Uniform rows keep their
existing submission path. Multiple quads from one grapheme, multi-cell
source characters and procedural decorations are outside this split.

For a block cursor, read the shaped row and cached glyph masks, including
contextual substitutions anchored elsewhere in the same word and adjacent
styled glyphs. Reuse the cursor scissor and grayscale AA. Empty cursor
cells away from italics skip replay. Bar and underline cursors are unchanged.

QEMU/KVM guest VT on llvmpipe, JetBrainsMono Nerd Font with native styles,
12 and 16 px. Compare mouse-down single-cell selections with the same
unselected row. Count changed RGB pixels outside the cell over the first
60 columns. There were nine selections per size on dark and white themes.

| Check | Before | After |
|---|---:|---:|
| Outside selection, 12 px | 42 | 0 |
| Outside selection, 16 px | 52 | 0 |
| Inside selected cell vs whole-row selection, 16 px, 20 cases | 259 | 0 |
| Cursor ink mask differences, 12 px | 92 | 10 |
| Cursor ink mask differences, 16 px | 168 | 11 |

The whole-row reference covered arrows, `===`, `!==` and italic f.
Twelve of 20 cells differed before the change. Releasing the selection,
hiding the cursor and editing the middle of `===` then restoring it
returned the checked areas to their original pixels. For the cursor
diagnostic compare eight positions per size with and without a block.
Classify ink by any RGB channel differing from the cell corner by more
than 15 levels. This is approximate because the block changes contrast
and AA. The assistant preferred the continuous arrow, three intact
strokes and slanted f at native size. No physical panel evaluation.

In a temporary release CPU benchmark, 20,000 cached cursor submissions
per batch, ABBA order, the old single-character path took about 6 ns.
Replaying a short word in a 100-column row took 166–167 ns. With a
repeated token and no separating spaces the cost rose to 1.59–1.60 µs
at 100 columns and 6.26–6.27 µs at 400 columns. These exclude GPU work,
selection, cache misses and presentation. Long unbroken lines cost more
because the renderer searches for glyphs reaching back across cells.
No end-to-end input latency or throughput claim.

The GLES regression uses a synthetic two-cell glyph with a negative
bearing. Each half must match the corresponding uniform-background
readback. It passed on llvmpipe and WSL D3D12. Rust tests passed
(330, 16 ignored).
All 50 QEMU regression cases passed, including wide cursors, row damage,
IME and 1,529 Unicode width checks with no mismatches.
The enclosing shell returned 143 despite the complete 50-pass result.json
and gallery. A separate wide-cursor, row-damage and mouse run exited 0.

### CJK bold and final review, 2026-12-17

The selected CJK fallback can have proportional Latin letters. Applying
the main font's monospace test would reject Noto Sans CJK JP. Instead,
check the regular glyph's advance against two cells and require the
matching family's bold glyph to have exactly the same advance. Limit
this to double-width characters after the main and symbol fonts miss.
Lookup is lazy. Cache the bold face or a failed lookup until resize.
For bold italic apply the existing shear to the real bold outline.
Keep synthesis when the face, glyph or compatible metrics are missing.
Dynamic fallback faces and half-width kana keep the previous behavior.

In a disposable KVM guest compare JetBrainsMono Nerd Font plus Noto
Sans CJK JP with and without the real CJK bold face. Use 12, 16 and
20 px, dark, white and blue backgrounds. At each size draw these rows
in regular and bold, then add a bold italic line.

```text
日本語の表示設定　東京駅「検索」 123 ABC Rust
編集 警告 認識 機能 構築 漢字 読書 資料 繊細
ありがとう、今日は良い天気です。 シンソツ
目日田国 書 議 量 鬱 霞 確認 ＡＢＣ ｶﾅ 終了
```

All regular rows matched pixel for pixel. Replacing 日 with 議 and
restoring it reproduced the original frames. The assistant preferred
the more open strokes of 警告 and 認識 at 16 and 20 px. At 12 px the
improvement was modest and 鬱 remained crowded. These are screenshot
observations. The WSL device had no physical display connector.

Review also found that selecting SGR 8 text could reveal its shape.
The old foreground matched the unselected background, which differed
from the highlight. Omit concealed glyphs and split regular shaping
runs at hidden cells. Keep their background paint. The QEMU mouse
test now selects a concealed X. Before the fix the selected cell had
66 RGB colors and the new check timed out. After the fix it was uniform.
Concealment is a display attribute and does not remove text from the grid.

#### Release comparison with main at ddf128d

One ABBA cycle, four disposable 1024×768 QEMU/KVM guests on llvmpipe.
Use the rows harness with 60 key events per case, 44 ms between sends.
Edit a single row, then replace it with a counter, bold 編集 警告 認識 構築
日本語 and italic foo->bar, moving the cursor back into the text each
time. Finish with one-line scrolling. Use DejaVu Sans Mono Nerd Font
Mono and Noto Sans CJK JP. Each pair below lists both runs in order
within that build. Timings use bcon's latency log. They exclude physical
display latency. The initial edit recorded 57–58 samples, the remaining
cases 60 each. The first baseline run overlapped local test activity.

| Case | Main total p50 ms | Branch total p50 ms | Main render p50 ms | Branch render p50 ms |
|---|---|---|---|---|
| Edit | 2.60 / 1.73 | 1.73 / 1.67 | 0.63 / 0.43 | 0.45 / 0.43 |
| Mixed styles | 1.70 / 1.74 | 1.71 / 1.77 | 0.44 / 0.44 | 0.43 / 0.46 |
| Scroll | 3.50 / 3.56 | 3.61 / 3.51 | 0.67 / 0.68 | 0.70 / 0.65 |

The first mixed-style sample increased from 5.13 / 4.93 ms to 10.96 /
13.76 ms. This includes the first style lookups, rasterization and other
branch changes. The two runs per build do not establish a speedup or
rule out a small regression. The quality benefit comes at a first-use
cost.

| Post-style memory, KiB | Main | Branch |
|---|---|---|
| RSS | 131636 / 131376 | 133956 / 134056 |
| Anonymous | 49032 / 48768 | 48940 / 49112 |
| Resident NotoSansCJK-Bold.ttc pages | 0 / 0 | 2316 / 2316 |

Before styled text the new process mapped no bold CJK pages. After
the mixed line, mean RSS was 2500 KiB higher, including 2316 KiB of
file-backed bold font pages. The longer debug sheets above added
4796–5036 KiB of RSS versus synthesized CJK bold. Actual residency will
vary by font, glyph set and memory pressure. Verify cold first use,
sustained scrolling, color fringing and zoom on physical Linux and
Parallels before extrapolating.

#### First mixed-style edit

A temporary debug trace measured 4.98 ms for 編, the first bold
ideograph. Matching the family took 0.29 ms and opening the bold face
another 2.49 ms. Other ideographs still paid for reading regular
outlines just to check their advances. Asking Linux to read ahead the
first 2 MiB on demand increased the time through face loading to 12.19 ms
in a separate trace. Drop the hint and keep startup unchanged.

Use FreeType's fast advance query for light hinting on scalable faces
without embedded strikes. Accept a full em within 1/64 px, then still
compare it with the rasterized bold glyph's advance. Use the previous
metric path for other widths, modes and unavailable fast metrics.
Rounding arbitrary 16.16 advances directly to pixels gave wrong results
for some half-width glyphs at odd sizes. In a host sweep at 9–26 px
of Noto Sans and Serif CJK, all 39,564 accepted samples agreed with
loading the regular glyph. The opt-in font test covers full-width and
fractional metrics. The 12, 16 and 20 px QEMU sheets matched the
pre-optimization native styles pixel for pixel at initial display,
replacement, restoration and selection.

Repeat with eight fresh QEMU/KVM guests on llvmpipe using the release
builds with real bold, A before and B after the metric optimization.
The earlier A build also predates grouping the block cursor arguments.
Run `tests/automation/qemu/test rows --mixed-styles A B B A B A A B`.
All three final frames matched across runs. Use the median across
guests for first samples and the median of per-guest medians after
excluding the first sample for repeated edits and scrolling.

| Metric | A | B |
|---|---:|---:|
| First mixed key to flip, ms | 11.68 | 9.27 |
| First mixed render, ms | 9.91 | 7.645 |
| Repeated mixed key to flip, ms | 1.685 | 1.685 |
| Regular edit key to flip, ms | 1.708 | 1.700 |
| Scroll key to flip, ms | 3.505 | 3.455 |
| CPU time for 60 mixed keys, ms | 155 | 155 |
| Process RSS after mixed edits, KiB | 134472 | 133398 |

First mixed key to flip fell 20.6% (11.07–12.52 to 8.69–10.35 ms).
The result applies to first use in this guest with the host page cache
uncontrolled. Real bold still costs more on first use than synthetic
bold on main. Four runs per build give little evidence for a change to
steady-state input or scrolling.

### Combining marks, variation sequences and Braille, 2026-12-17

Baseline `3af9474`. NFC already collapses many sequences such as decomposed
が. For a cell containing x followed by U+0301 or U+0323, the regular
shaper only saw x. Both marks disappeared. The pinned QEMU font produced
identical pixels for all three. For 葛 followed by U+E0100 or U+E01EF,
both sequences had the same base shape and the next blank contained 13
colors. The extended QEMU Unicode check failed on the baseline.

Use the cluster offsets in [Ghostty](https://github.com/ghostty-org/ghostty/blob/main/src/font/shaper/harfbuzz.zig)
and the font-specific glyph positions in [WezTerm](https://github.com/wezterm/wezterm/blob/main/wezterm-font/src/shaper/harfbuzz.rs)
as references. Split multi-scalar cells out of single-character ligature
runs. For regular text, resolve combining sequences within the main face
using rustybuzz. Keep all glyphs and offsets local to their PTY cell.
Cache up to 512 layouts including misses, clear on atlas reset and reuse
individual masks. Replay them under block cursors and split overlapping
ink at selection boundaries. Check the main and configured CJK faces
for an exact base plus variation selector with FreeType. Keep selectors
in the grid but never draw a missing selector as a separate square.
In the guest, VS17 selects a distinct 葛 and the unsupported VS256 leaves
the following space empty. Styled text retains its existing character
fallback, with invisible selectors. Positioning marks across multiple
faces and shaping arbitrary scripts across cells remain open.

[kitty's Braille implementation](https://github.com/kovidgoyal/kitty/blob/master/kitty/decorations.c)
suggested using a regular two-by-four grid. The original font had a
large gap between adjacent runs and the weight changed under SGR bold.
The first prototype with square dots at half the smaller pitch was
too faint, particularly at 12 px. Use about 60% of the smaller pitch,
round each center independently and soften the corners of dots at
least three pixels wide. Pack each pattern once as a neutral mask and
reuse it for all styles. No additional draw per dot. Existing block
elements and Powerline shapes are unchanged.

Check with `tests/automation/qemu/test --only unicode btop` and inspect:

```text
|x|x́|x̣|x̄|ẍ|f́|ȧ́|q́|q̣|o̸|é|->|!=|==|
|か|か゚|カ゚|ぱ|葛󠄀|葛󠄁|漢|日本語| A̋ B̄ x̂
⣀⣠⣤⣶⣾⣿⣿⣷⣦⣄⣀ ⡇⢸⡇⢸⡇⢸ ⣿⣿⣿ ⠁⠂⠄⡀⢀⠠⠐⠈
▁▂▃▄▅▆▇█  ⠁⠒⠤⣀⣀⠤⠒⠉⠉⠒⠤⣀⣀⠤⠒⠉ ⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏
```

#### Disposable guest timings

One ABBA run of release binaries in four fresh 1024×768 QEMU/KVM guests
with llvmpipe. Adapt the rows workload to send 60 keys per case at 44 ms
intervals. After the regular edit, replace 80 cells with successive Braille
patterns (start at U+2800, increment each column and each key), then repeat
`x́ x̣ 葛󠄀 ` eight times on the edited row, then scroll one line per key.
Use a changing counter for each edit. The table gives key-to-flip medians
in ms after the first recorded sample, both guests per build.

| Workload | Before | After |
|---|---|---|
| Ordinary edit | 1.85 / 1.72 | 1.72 / 1.70 |
| Braille | 1.95 / 1.99 | 1.86 / 1.90 |
| Combining marks and variation selectors | 1.80 / 1.82 | 1.77 / 1.75 |
| Scroll | 3.64 / 3.57 | 3.47 / 3.58 |

The first Braille render took 2.85 / 2.64 ms before and 1.20 / 1.16 ms
after. First mark renders took 1.37 / 1.71 and 1.58 / 1.47 ms. RSS after
the marks row was 131388 / 131044 and 131268 / 131224 KiB. Each graph
sequence used 190 / 200 and 170 / 190 ms of guest process CPU time.
The first baseline overlapped a separate negative test during warm-up.
Two guests per build give little evidence of a steady-state speed change.

#### Font and display matrix

Use the surfaceless EGL capture path with llvmpipe at 12, 14, 16, 20 and
28 px. Capture light, normal and no hinting for each pair. Samples include
`Rust 1Il| 日本語の細い線 編集 警告 認識「東京」123 abc` on black,
white and tinted backgrounds. These are screenshot judgments by the
assistant, without a human panel study.

| Main | Japanese fallback | Impression at 16 px |
|---|---|---|
| JetBrains Mono | Noto Sans CJK JP | Clear separation in 警告, generous spacing |
| Cascadia Code | BIZ UDGothic | Compact, readable, balanced weight across scripts |
| Iosevka | M PLUS 1 Code | Tight spacing, particularly between complex kanji |
| IBM Plex Mono | IBM Plex Sans JP | Delicate strokes on white |
| Fira Code | Cica | Japanese looks small next to Latin |
| Hack | UDEV Gothic | Clear numerals and moderate spacing |

Keep light hinting as the default. At 12 px changing hinting did not
solve tight spacing. At 28 px the changes were small. Avoid hard-coded
per-font scaling or threshold changes.

Add six trials per size to the first pair with light hinting, giving
120 captures total. Compare BGR, vertical RGB, vertical BGR, grayscale,
fringe reduction 0.5 and a 65% mix toward maximum coverage for colored
text. Swapping RGB and BGR exactly reversed red and blue in the black
on white sample in both orientations. Grayscale had neutral channels.

For red and blue text on black, project each linear RGB sample onto the
solid foreground vector. Divide summed perpendicular distances by summed
projected lengths as a color error proxy. At 16 px both colors measured
5.0% with the default, 2.9% with fringe reduction 0.5 and 1.5% with
the 65% mix. The latter increased summed coverage by about 19% and
looked heavy. Keep existing defaults. The metric does not describe
physical emitter geometry.

WSL exposed no connected DRM panel. On physical Linux and ARM64
Parallels check panel order, scaling, 90/270-degree rotation, actual
colored edges and sustained graph updates. Compare grayscale on OLED
at normal viewing distance before changing any defaults.

#### Verification

With JetBrainsMono Nerd Font and Noto Sans CJK JP, the 12, 16 and
20 px release frames matched the chosen prototype exactly. Replacing
x + acute and restoring it reproduced every pixel. Showing the steady
block cursor changed just its cell and hiding it restored the frame.
The accent was visible on the block and in the highlighted selection.
Two additional QEMU runs at 16 px used 90° with VRGB and 270° with
VBGR. Both reported vertical LCD rendering and restored the logical
800×1024 frame after editing and cursor movement. This checks software
rotation only.

All 50 QEMU/KVM cases passed with llvmpipe, including Unicode, btop,
selection, IME, Kitty and Sixel. The width check had zero mismatches
in 1,529 cases. The default Rust suite passed 332 tests with 17 ignored.
Six opt-in font and shaper tests passed. The GPU text benchmark also
completed on llvmpipe and WSL D3D12 (RTX 4070 Ti).

## Thin strokes on light backgrounds, 2026-12-17

On Parallels ARM64 (virgl), compare 7150132 with the revised renderer
using DejaVu Sans Mono and Noto Sans CJK JP. Print the following lines
in regular and bold with true black on white, then reverse the colors.

```text
編集 警告 認識 機能 構築 漢字 読書 資料 繊細  ぬ め 目 日 量 鬱
東京駅の乗換案内を検索。設定を確認してから、次へ進みます。
```

At 16 px the central horizontal stroke of 警 spans two rows. Its middle
pixels were #ddd on white. Raising the previous quadratic coefficient
to 0.95 brought them to #bdbdbd but also made verticals look heavy.
Interpolating toward mean LCD coverage instead of the maximum for
dark ink allowed stronger correction of the weak horizontal samples.
The selected curve produced #979797. The first two regular rows on
black were unchanged at 12, 14, 16 and 20 px.

For each channel after LCD mixing, use
`a + d * a * (1 - a) * (2.4 - 1.65 * a)`, where d is the positive
difference between linear background and foreground luminance.
This replaces the size-dependent weights above. Even at d = 1 the
minimum derivative is above 0.08. The GPU test checks a 256-step
ramp through zoom changes and bounds the brightness of sample 96.

Separately reduce partial coverage in native bold CJK bitmaps by
`0.5 * a * (1 - a)` before caching. Stronger thinning made bold harder
to distinguish from regular. At 16 px I found the openings in 認識
easier to follow on black. Dense 鬱 still looks crowded at 12 px.
These observations are from screenshots without a physical panel test.

### Preserve gaps in grayscale CJK bold

For native CJK bold and bold italic, compare each grayscale sample with
the original samples immediately to its left and right, then above and
below it. Take the smaller coverage in each pair and the larger of those
two minima. A missing neighbor counts as zero. Where that value exceeds
the center coverage `a`, use the difference `gap` to increase the
coefficient from 0.5 to `0.5 + 1.6 * gap`. Clamp the resulting coverage
to zero. This clears narrow gaps in 識 and 構 while retaining the existing
weight on outer edges. LCD rendering keeps the per-channel curve above.

Compare the sample lines above at 12, 14, 16 and 20 px with
`font.render_mode` omitted. Check that regular text, including the faint
horizontal strokes in 警, matches the original grayscale rendering.

## Small grayscale text in the renderer

These adjustments run automatically at 14–18 px with light hinting.
Other sizes, LCD modes and hinting settings keep their existing rendering.
No adjustment changes the cell dimensions or the text advance.

- For regular text from the configured CJK fallback, fit groups of crowded
  horizontal strokes before rasterization. Preserve openings in compressed
  rows. When an extra row would protrude below the original bottom, use
  space above the glyph if available. Keep balanced growth at both ends.
- For unfitted Han and kana with cubic curves in that same path, subdivide
  the hinted outline and balance partial coverage along diagonals, close
  verticals and tight turns. Leave unsupported outlines to FreeType.
  Reposition detached voicing marks only on full-em kana with a matching
  pair of short strokes or nested ring contours and room above the base.
  Joined marks keep their original positions.
- For those cubic masks and for narrow glyphs up to three quarters of an
  em, adjust the contrast of dark ink against lighter backgrounds. This
  also covers styled Latin text. Fitted full-em Han and generated box or
  braille cells keep the original contrast curve.

The sections below record individual trials in order. Measurements use
Noto Sans CJK JP and DejaVu Sans Mono. The checks use outline geometry
and metrics, so results can differ with other fonts.

## Dense Han strokes at 16 px (2026-12-26)

The baseline was 1a719ec. In the regular Noto Sans CJK JP outline of 警,
the center of a thin horizontal stroke fell on a pixel boundary. FreeType
returned 95/255 on both rows at the center. The adjacent strokes also
filled the rows on either side. A coverage curve alone cannot put the
missing space back between these lines.

The [character complexity study](https://doi.org/10.1002/hfm.20663)
motivated testing stroke separation in complex characters. It does not
validate this implementation or measure Japanese terminal use. Other
references were FreeType's [rendering notes](https://freetype.org/freetype2/docs/hinting/text-rendering-general.html),
its [CJK edge fitting](https://github.com/freetype/freetype/blob/master/src/autofit/afcjk.c)
and [WezTerm's FreeType rasterizer](https://github.com/wezterm/wezterm/blob/main/wezterm-font/src/rasterizer/freetype.rs).

The first trial matched isolated rectangles and moved only 36 regular
glyphs in U+4E00–U+9FFF at 16 px. The current trial pairs overlapping
horizontal edges with opposite directions. It moves groups of at least
three crowded strokes toward alternate pixel centers before rasterization.
An intermediate version moved nearby points abruptly. The current mapping
interpolates between stems and checks the destination cell bounds. The
maximum displacement is one pixel in either direction. This can make a
dense character two pixels taller. The advance, baseline and row height
stay fixed. Only the regular CJK fallback path at 14–18 px with light
hinting and grayscale coverage opts in. No shader or LCD change.

On Ubuntu ARM64 in Parallels, DejaVu Sans Mono and Noto Sans CJK JP,
virgl, 1024×768, 10×20 cells, the fit changed 585 of 20,992 regular Han
outlines tested at 16 px. This count measures changes, not preferences.
The strokes in 警, 書 and 量 were easier to separate on dark and white
backgrounds. The original and fitted crops of 察 and 告 were identical.
Some characters look taller, particularly in consecutive dense rows.
The upper part of 警 is still crowded. Inspect the following at native
resolution, then zoom with nearest-neighbor sampling to check the gaps.

```sh
for style in '97;40' '30;107' '37;40' '1;97;40'; do
    printf '\033[%sm警察警告    警報を確認してください。  警戒情報  0123456789\033[K\033[m\n' "$style"
    printf '\033[%sm警 罰 書 量 層 責 償 履 響 導 費 賃  認識 機能 構築\033[K\033[m\n' "$style"
done
cargo test --locked --bin bcon dense_han -- --ignored
```

A separate optimized FreeType loop loaded and rendered each code point once
per pass without an atlas. Four alternating pairs (ABBA BAAB) took
13.56/15.20/14.41/13.23 µs per glyph for the baseline and
17.09/16.28/14.69/14.32 µs with fitting. The extra work applies on cache
misses. These timings exclude layout, uploads and presentation. Physical
panels, other CJK families and end-to-end latency remain unverified.

### Proportions after separating the strokes

Compared with 1913c85 on the same Parallels guest. Compressing the outline
back into its original height closed the bottom opening of 警. Widening all
complex characters made the stroke weight less consistent across a line.
The retained trial uses only the extra height from the first fit to set a
width budget. Full-em Han glyphs need at least two spare pixels on each
side. The mapping distributes up to one extra pixel per side, giving less
to columns containing long vertical edges. It keeps the original advance,
vertical coordinates from the first fit and horizontal subpixel offset.

At 16 px, the visible bounds of 警 changed from 16×18 to 18×18 pixels
in the black prompt capture (5% luminance threshold). The horizontal gaps
survived. The character looks less elongated but still slightly larger
than 察. The change is most visible in 警察警告 and 警報. It is subtle
in running prose. The full-em regular face scan over U+4E00–U+9FFF found
580 wider outlines at 16 px with 10×20 cells, 335 at 18 px with 11×23
cells and none at 14 px with 8×18 cells. The narrower cells keep the
previous vertical fit. These counts describe outline changes, not an
assessment of every glyph. No manual font setting was added.

### Reducing the size difference in 警察 and 警告

In 64c98c2 the two extra rows in 警 and the matching width increase
made it stand out in a sentence. Restoring the original 16 px height
crowded the top of 敬 or closed the lower 口, depending on where the
outline was compressed.

The new fit only reconsiders outlines that grew by two whole pixels.
On the longer side of the fitted strokes it looks for two adjacent
rows away from both the strokes and the outer edge. A horizontal edge
within a quarter pixel of the shared boundary rules out that pair,
including short edges around small openings. Over the selected pair
the displacement drops from one pixel to zero. This restores one edge
of the glyph and limits the extra width to a quarter pixel per side.
The previous fit stays in place if there is no suitable pair.

In the same 16 px Parallels prompt, 警 measured 16×17 instead of 18×18
at the same 5% threshold. Its top aligned with 察 and 告. The bottom
still extended one pixel farther. Both neighboring glyphs matched their
previous captures pixel for pixel. The four strokes above 口 remained
separate at all three horizontal phases in the FreeType test. At native
size the difference was clearest in 警察警告 and more subtle in prose.
The left side of 敬 still has very little space.

Of the 20,992 regular Noto Sans CJK JP outlines scanned at 16 px, the
same 585 received a fit. Relative to 64c98c2, 31 of them changed in
both the dark and light terminal captures. In the FreeType scan, counting
rows between the first and last samples with coverage at least 10/255,
134 glyphs still gained two rows over the unfitted font, down from 165.
The scan checks geometry. It does not establish the quality of every
glyph or other font families.

### Preserving small openings near a compressed row

Against 324a529, the remaining concern in 警 was the contrast between
the crowded upper strokes and the open rows of 言. Lightening the
entire dense region weakened lines. Shortening the first horizontal
stroke also changed the proportions of 言.

The retained trial leaves the outline intact. For a two-row fit, the
grayscale rasterizer inspects the combined row and two rows on either
side. A sample must have stronger neighbors on opposite sides and a
stronger neighbor on the other axis. This protects thin strokes that
dip in coverage along their length but form a peak across it.
The adjustment removes three quarters of the local difference, capped
at half the original coverage. It runs once on a glyph cache miss.

At 16 px, the Parallels prompt showed 13 changed pixels in the top of
each 警, with the same 16×17 bounds. 言 within 警, 察 and 告 matched
the previous capture. The gap below the crossing in the upper right
was clearer at high magnification. The difference at 1× was small.
The top still looks crowded. All 31 compacted glyphs changed on both
backgrounds in the 585-glyph sheet.

An outline comparison over U+4E00–U+9FFF at 14–18 px and all three
horizontal phases found no point changes from 324a529. For each compacted
mask the check also verified that every nonzero sample retained at least
half its original coverage and that changes stayed within the five rows.

### Keeping the lower edge of 警 level with 報

In 8cba63f the 17 px 警 and the 16 px 報 shared a top edge. The bottom
of 口 in 警 fell one row below 報. A trial that lowered glyphs based on
their center of mass moved 費 and 賃 but left 警報 unchanged. That trial
was reverted.

When fitting adds one pixel row below the original outline control box
and leaves the top row unchanged, the renderer raises the glyph by one
pixel if the cell has room above. It adjusts the vertical bearing after
opening the gaps in the mask. This preserves the grayscale samples.
Glyphs that grow on both sides keep their placement.

In the 16 px Ubuntu Server capture on Parallels, counting from row zero
at the top of the cell, 警 moved from rows 1–17 to 0–16. 報, 察 and 告
stayed on rows 1–16. On both dark and light backgrounds, 241 of the 585
fitted Noto Sans CJK JP glyphs moved up exactly one pixel compared with
8cba63f. The other 344 matched pixel for pixel. The control box can
include points outside the visible strokes, so the placement rule alone
does not guarantee a common visible edge for every pair.

### Curves and thin diagonals at 14–18 px

In 4392cce the outer arc of の had a flat spot, and the short stroke on
the right of か alternated between thick and thin rows. Two effects
contributed. [FreeType's grayscale renderer](https://github.com/freetype/freetype/blob/master/src/smooth/ftgrays.c#L40-L64)
computes pixel coverage from line segments that approximate the curves.
The default gamma and contrast settings also discard coverage up to
23/255. At a thin diagonal, one nearly solid pixel with two weak edges
can look narrower than two moderately covered pixels.

Keep light hinting and the original cell and phase. For cubic outlines
in the regular grayscale kana and Han fallback, choose the number of
segments per cubic with [Wang's formula as used in Skia](https://github.com/google/skia/blob/main/src/gpu/tessellate/WangsFormula.h#L22-L31).
The target deviation is 1/64 px before rounding. FreeType fills that
polygon at the original size. Leave crowded Han with a stem fit on the
previous path, including the placement and small openings in 警.

Refining the polygon alone improved the arc but left the weight variation
in か. Raising weak edges throughout a glyph thickened corners in く and
へ. The retained trial only reinforces two nonempty, lightly covered edges
opposite each other around a strong diagonal. It skips local gaps and adds
at most 10/255 to an edge. The shader and the atlas format are unchanged.

In Parallels on Ubuntu Server, with Hack Nerd Font Mono and Noto Sans CJK
JP at 16 px, the green-channel differences from the background summed
across rows 6–9 of the right stroke in か were as follows. Rows and columns
start at zero in a 20×20 double cell. The sum covers columns 13–18.

| Background | 4392cce | Refined |
| --- | --- | --- |
| Dark | 345, 317, 345, 319 | 346, 339, 344, 347 |
| White | 356, 283, 358, 294 | 356, 306, 357, 317 |

At actual size the change was subtle. The right edge of の looked rounder.
The diagonal in か still varied in weight on white. The captured 警, bold
rows and Latin sample matched the baseline pixel for pixel. These checks
cover VM captures only.

For a separate geometric check, scale each hinted outline by 32 on both
axes and average its coverage back into the original pixel grid. At 16 px
all 88 eligible characters in the sample moved closer to this reference.
Summed absolute differences in 8-bit coverage fell from 504 to 152 for
か, 1173 to 194 for の, 614 to 83 for 人 and 555 to 112 for 永. The
reference approximates area coverage. It does not measure legibility.

A scan of 21,168 kana and Han characters at 14–18 px in three horizontal
phases found no changes to mask dimensions or bearings. A 16 px pass on
the ARM64 guest took about 12–15 microseconds per glyph originally and
16–18 with refinement. Rendering a 4× bitmap per axis and downsampling
took about 32 microseconds. These timings include loading and rasterizing
each glyph once. Cached draws do not repeat the work.

### Balancing curved strokes on light backgrounds

Compared with 40e4e23, dark text on a white cell had more variation in
stroke weight than the same text in reverse. Leave grayscale contrast
clipping in place. For small CJK masks from the cubic rasterizer only,
replace the dark-ink coefficient with `6.25 / (1 + 7.5 a) + 0.1875`,
where a is the coverage after gamma and contrast. This approximates the
sRGB difference from the background when swapping white and #282c34.
The fully corrected curve is concave and its derivative at one is above
0.077. Interpolation with uncorrected coverage keeps the endpoints and
monotonicity. The R8 renderer carries the selection in the unused LCD
mix attribute. The atlas format and instance size stay the same.

[Skia's mask correction](https://github.com/google/skia/blob/main/src/core/SkMaskGamma.cpp#L68-L115)
informed the comparison. Applying the new curve to every grayscale glyph
lightened the fitted strokes in 警 and darkened the Latin sample. Testing
only weak edges with four extra texture reads still left a thin row in
か. The retained version leaves both categories alone.

Separately, let the existing diagonal adjustment lift each edge by up to
five more coverage levels when one side falls near the contrast cutoff.
This change affects both polarities. Across 21,168 characters at 14–18 px
and three horizontal phases it preserved all mask dimensions, bearings,
advances and empty pixels.

In the same 16 px guest, the range of row sums for the right stroke of
か fell from 51 to 8 on white and remained 8 on dark. On the upper right
of の (columns 14–18, rows 6–10) the range fell from 41 to 13 on white
and 27 to 13 on dark. The captured 16 px 警, Latin sample and bold rows
matched the previous version. At 14 px 警 did not get a stem fit and
its middle strokes still looked crowded. Pure black on white showed
less improvement than the default colors. These are comparisons of
pixel intensities, not a psychophysical measure of perceived weight.

### Keeping the lower box open across sizes

At 14, 15 and 17 px the centered fit in 4ef4f78 skipped 警. Six strokes
in 言 need eleven rows, counting the five gaps. Centering all six
required too much motion. The six can also split into a single stroke
and a group of five, as in 誓 at 16 px, when the bottom box is already
two pixels high between stroke centers.

Try a second fit only after the normal groups fail. Check that the six
bottom strokes overlap, with a long bar across the character above the
box and the two short strokes. Allow the full two-pixel spacing in this
group. Place the base one row below its original center and keep the feet
on the same row. Preserve the space immediately above 言 and taper the
remaining shift to one pixel at the top. Starting the taper immediately
above 言 darkened the opening in the upper left of 敬. The two openings
are tested separately, following a failure mode in
[Yasumoto et al., Interaction 1998, Fig. 7](https://www.interaction-ipsj.org/archives/paper1998/pdf1998/paper98-049.pdf#page=6).
Their study used stroke fonts. The checks here use grayscale CFF outlines.

Across U+4E00–U+9FFF in Noto Sans CJK JP the additional fit affected
9, 5, 7, 4 and 0 characters at 14 through 18 px respectively, in each
of three phases. All previous fits retained their outline and placement.
In the Ubuntu Server console, 警 grew by one row at each end at 14 and
15 px and only at the top at 17 px. The bottom aligned with 報 at 17 px.
Keeping the original bottom at 14 px left too little detail in 敬.
At 16 and 18 px the existing alignment of 警 was unchanged.

### Adjacent vertical strokes

At 16 px two vertical strokes on the left of 風 each straddle a pixel
boundary. The four neighboring pixels had almost equal coverage for
three rows. In the cubic mask, look for two pairs of approximately one
pixel of coverage with clear flanks and similar values on consecutive
rows. Transfer up to 24/255 from each inner pixel to its outer neighbor.
The equal transfers preserve both total coverage and its first moment
across the row. The mask bounds and the instance data stay the same.

In the 16 px guest at phase zero, the green-channel contrast difference
between the outer and inner pairs in 風, averaged per pair and rounded
toward zero, changed from −1, 6, 18 to 36, 43, 56 on dark. A stronger
middle-row adjustment made a visible dent in the vertical in 凧. Moving
40 levels throughout a run gave a clearer gap in 風 but more abrupt
transitions at the ends in other characters.

In a scan of 21,168 characters at 16 px and phase zero, 253 of the 20,163
cubic masks changed. Across 14–18 px and three phases all changes were
in Han characters. The scan checked both moments row by row and verified
reflection symmetry. The extra mask pass took about 0.65 microseconds
per 16 px glyph on the Mac, measured without font loading or drawing.

### Separating kana voicing marks

At 16 px in d656fc0, the left stroke of the dakuten in ご touched the
upper horizontal. The small rings in ぱ and ぴ also ran into the base.
Use canonical decomposition to select voiced kana, then look for the
two detached CFF contours. Check their geometry and the control box
before translating the flattened points. Keep the base on its original
grid, preserve the width and advance, and allow at most one additional
row at the top of the mask, within the cell ascent.

For dakuten, move the inner stroke up by at most one pixel. Give the
outer stroke up to another quarter pixel above and half a pixel to the
right. Limit the inner lift if both margins are tight. Moving both strokes
right made the gap between them less distinct at some phases. Leave low
marks alone in glyphs such as ぐ and で, where the base passes above the
mark. Move a detached handakuten by one whole row only if a base control
point comes within a pixel of the ring. This preserves the ring's shape
in ぱ and avoids raising an already isolated ring in ぺ.

Compare the separate masks of the base and each mark by taking the
maximum of the smaller coverage values at coincident or edge-adjacent
pixels. This measures contact on the pixel grid. In Noto Sans CJK JP,
36 characters had a detached pair at the top. Over all five sizes and
three phases, mean contact with the base fell from 71 to 17 out of 255.
Mean contact between the dots fell from 76 to 33. Neither score increased
in any of the 540 cases. In the 16 px guest, the marks in が, ぎ, ご and
ず looked clearer in both polarities. Joined outlines, including ぼ and
ぽ in this font, still use the original mark placement.

In a separate timing run on the ARM64 guest, restricting the vertical
stroke pass to Han reduced the median time to load and rasterize a kana
glyph from 9.53 to 9.13 microseconds at 16 px. At each size the scan of
21,168 characters in three phases found identical masks, and all five
Ubuntu Server screenshots matched the unoptimized version byte for byte.

### Following the center of a kana curve

In 246dec7, the lower sweep of ヴ had a visible step on white. When
the lighter edge of a diagonal falls near the contrast cutoff, the
visible center moves toward the other edge. In ぼ, two rows near the
top of the left stroke looked thinner than the rest. Moving the stroke
sideways sharpened its middle but introduced a kink near the hook.

Keep the outline and placement fixed. On isolated diagonals in the
small grayscale kana path, transfer up to 10/255 of mask coverage from
the stronger edge to the weaker one. Limit the transfer as the stronger
edge approaches full coverage, especially to avoid overcorrecting white
on black. Reduce the existing symmetric lift when the transfer already
makes the weak edge more visible. For narrow sections with combined
edge coverage between 32 and 88, allow up to three more levels per edge,
or up to ten on the sole covered edge. Leave zero samples empty.

In the 16 px Ubuntu Server capture with Noto Sans CJK JP, measure the
absolute green-channel difference from the background in each pixel
of a 20×20 cell. For ヴ, take the vertical centroid of those differences
in columns 9 and 10 over rows 10–17, counting from zero. The distance
between the two centers was 0.65 px in the mask before stroke adjustments.
For ぼ, sum the differences across columns 2–6 and take the range of
those sums over rows 4–9.

| Foreground on white | ヴ before | ヴ after | ぼ before | ぼ after |
| --- | ---: | ---: | ---: | ---: |
| #282c34 | 0.86 px | 0.71 px | 24 | 13 |
| #000000 | 0.81 px | 0.68 px | 19 | 19 |

The change at reading size was subtle. The lower loop of ぼ still
looked angular. The range for the upper right of の stayed at 13 on
the default white background and rose from 25 to 27 for white on pure
black. At 14 px the captured ぼ was unchanged. Across 21,168 characters
at 14–18 px in three horizontal phases, only kana masks changed. All
dimensions, bearings, advances and empty pixels were preserved.

### Keeping the weight at tight turns

In e415584 the bottom of ひ and the tops of the arcs in つ and ら
lost weight at a local maximum of coverage. A nearly horizontal or
vertical section can have the same problem as a diagonal. Some faint
corners on the outside of the turn also fell below the contrast cutoff.

For small grayscale kana, restore partially covered corners with an
inked diagonal and clear space outside. Compare adjacent cross sections
after that and the original diagonal correction. If both neighbors
have more visible edge coverage, lift the weak edge where it continues
into a neighbor and share the correction with the stronger one. Raising
only the stronger edge moved the center of the line too far. Use the
same scratch space as the diagonal pass and leave zero samples blank.

In the 16 px guest, sum green-channel differences from white in three
consecutive columns at each turn. As above, coordinates start at zero.
The foreground is #282c34.

| Turn | Columns | Rows | Before | After |
| --- | --- | --- | --- | --- |
| ひ | 7–9 | 13–17 | 338, 300, 323 | 338, 322, 323 |
| つ | 10–12 | 3–7 | 301, 263, 304 | 301, 296, 304 |
| ら | 10–12 | 6–10 | 266, 241, 293 | 266, 268, 293 |

The difference at reading size was small. The same dips were reduced
on the reversed palette. Some corners looked heavier in white on pure
black, particularly in へ. A stronger corner adjustment accentuated
that effect. Across 21,168 characters at 14–18 px and three phases, the
changes were confined to kana and preserved empty pixels and metrics.
The median time to load and rasterize a 16 px kana on the ARM64 guest
went from 9.56 to 10.08 microseconds over six runs per version. Only
cache misses incur this cost.

### Small letters, digits and symbols on white

In DejaVu Sans Mono, 4, L and = looked lighter on white than in the
reverse palette. At 16 px the sums of green-channel differences from
the background were 95.1%, 93.4% and 93.4% of the reversed sums. The
existing grayscale contrast curve for refined CJK masks brought all
three within 0.5% of the reversed sums.

Select that curve for light-hinted grayscale glyphs at 14–18 px with a
positive advance of at most 3/4 em. This also covers narrow punctuation
and symbols. Use the same selection for preloaded ASCII, glyph IDs,
styled text and fractional origins. Originally the narrow glyphs kept
FreeType's bitmap. The following tests revisit their coverage.
Full-em fitted Han, generated box arms, generated braille and
LCD masks retain their previous treatment.

With pure black ink, keeping the same coefficients made the edges too
light relative to the available contrast. Matching white on pure black
instead made small eights look heavy. Use the fractional edge contrast
of the default dark ink on white as the target. For the selected masks,
including refined CJK, interpolate the numerator from 6.25 to 7.5 and
the constant term from 0.1875 to 0.1 as the foreground approaches black.
Use the square of the remaining distance below 0.025 in the brightest
linear RGB channel, normalized by 0.025. This keeps the same denominator
and leaves the default palette's curve in place. At either endpoint the
corrected coverage is concave with positive slope at full coverage.
Intermediate curves are convex combinations of the endpoints.

In the Ubuntu Server captures, compare the intermediate pixels of digits,
uppercase letters, lowercase letters and punctuation with the colors
#282c34 and white swapped. At 16 px the mean absolute difference between
the two green-channel contrasts fell from 8.16 to 0.48 levels out of 255.
The maximum fell from 19 to 2 at every size tested. For pure black ink
on white, the largest deviation from the default dark ink after scaling
its contrast from 211 to 255 fell from 20 to 3. The two dark-background
Latin samples were unchanged. These measurements describe the VM pixels,
not perceived contrast on a physical panel.

### Narrow curves, diagonal strokes and overlapping outlines

At 14–18 px in light-hinted grayscale mode, render narrow curves at
four times the resolution after hinting. Average each 4×4 block within
one destination pixel. In a local comparison with a 16× reference, the
mean absolute error of 8,292 masks fell from 2.093 to 0.418 on a 0–255
scale. This adds work on cache misses. Rendering 94 uncached ASCII
characters at 16 px in DejaVu Sans Mono took about 350 microseconds,
up from 204 in the same local harness.

For narrow polygons use the native resolution. If the outline has a
diagonal, balance the two edges of isolated diagonal strokes. On white,
the mean RMS distance of slash and backslash row centroids from a fitted
line across five sizes and three phases fell from 0.090 to 0.068 px in
DejaVu Sans Mono. Keep overlapping outlines on FreeType's normal path
to retain the treatment of joins in Cascadia Code. Applying the same
4× sampling to cubic kana made stroke weight less consistent at the
bottom of ひ and つ, so their existing path stays in place.

### Colored ink on bright backgrounds

A single grayscale coverage value can give saturated text a pale rim.
Let d be the linear RGB difference between background and foreground,
w the luminance weights, and s = dot(w, d). For dark colored ink on bright
paper, adjust the per-channel contrast coefficients by a common factor
times d − dot(w, d × d) / s, with componentwise multiplication. The
luminance change sums to zero. The scalar coefficient still supplies
alpha. Bound the factor so every channel stays monotone as coverage
increases, even when a channel crosses its background value.

In a 16 px Ubuntu Server sample with nine foreground colors on white,
measure intermediate pixels by their RMS distance per component from
the straight line between ink and paper in sRGB. The mean over colors
fell from about 8 to 4 levels in samples with Noto Sans CJK JP, Noto
Serif CJK JP and IPAMincho. This measures a color shift in one encoding.
Use the GPU ramp tests for linear luminance and inspect text at normal
size for legibility.

See the [Japanese console trials](text-plan/console-quality.ja.md) for
the dense Mincho and Gothic comparisons, mixed-script baselines, named
weights, native bold and automatic font selection. The
[glyph comparison tool](../tests/automation/README.md#finding-glyphs-to-inspect)
helps identify cells to inspect.

### Compare small masks before caching

These changes apply to the existing 14–18 px light-hinted grayscale
paths. The atlas stores just the result. There are no per-character
offsets or extra atlas entries.

- For a short bend in a kana stroke, estimate the weight of the middle
  one or two samples and the two shoulders on both light and dark
  backgrounds. Support only a dip in both estimates. Existing coverage
  can become more visible at a faint edge. Empty samples stay empty.
- At the first in-cell Han glyph on each face and size, sample unhinted
  田 without the subpixel translation. Require three distinct strokes on
  each axis. Use the ratio of horizontal to vertical thickness to support
  thin horizontal ridges by at most 28/255, tapering off near changes
  in thickness. A missing or unsuitable probe disables this adjustment.
  Native bold gets it after its gap adjustment. Resizing clears the probe.
- For risky light Han stacks, compare small raw masks after width fitting.
  If bars lack a shared column, the original can win when fitting would
  merge strokes. For a detached lower tip that gains a visible row, try
  shortening it without moving the bars. Require the original bottom,
  preserved openings at both thresholds and at least 95% of the fitted
  vertical contrast. A larger displacement of six lower bars needs five
  pixels above them, an extra opening, at least 80% of the original ink
  and no lower visible edge. Preview failure rules out the larger shift.
  These comparisons precede any bold gap and hairline adjustments.
- For regular full-em Han with two spare pixels on each side and no
  vertical fit, look for a single central gap narrower than one pixel.
  Translate each part outwards by 1/8 px only if both have sufficient
  vertical edges and both reduce their length-weighted split coverage.
  For edge fraction `f` this measure is `f * (1 - f)`. The outer columns,
  vertical positions and advance remain fixed.

### Additional small text and variable font trials

- For a sloping kana edge near the contrast cutoff, require a continuous
  stroke and a change of edge strength on both sides of the sample.
  Raise a faint sample to 28/255 and reduce its stronger counterpart by
  10/255 if still unchanged. This helps center the visible stroke.
- Within a fit of six horizontal bars, try returning up to a quarter of
  a pixel to the upper component. Require a stable bottom, no fewer
  openings, no ink loss and at least 1% more vertical contrast.
- At 12–13 px, if the usual fit fails, try a compact group of at least
  four horizontal strokes sharing a column. Keep the lower edge fixed
  at two thresholds, allow at most one extra row above and require at
  least 5% more vertical contrast and ink within 10% of the original.
  Count the maximum number of separate runs in any column. Neither
  threshold (96 or 105) may lose runs, and the new count at 105 must
  exceed the original count at 96. Reject unmeasurable masks.
- For a named variable font instance, read design and normalized
  coordinates from FreeType. Apply the design coordinates to the shaper
  and check its normalized coordinates, including the font’s axis
  mapping. Support up to 31 axes. If coordinates cannot be matched,
  use the base face for main text and skip operator shaping with that
  styled face.
- A named weight of 800 or 900 can already be the regular face. On the
  small grayscale path, open inner gaps of full-em Han once. For
  synthetic bold or bold italic, strengthen partial coverage of full-em
  Han and kana by at most 32/255. Use the corresponding upright or
  slanted mask without expanding its outline again. This applies to
  in-cell glyphs, including Japanese fallback fonts. Real bold keeps
  its own gap and hairline adjustments.

See the [console comparisons](text-plan/console-quality.ja.md) for the
test faces, rejected variants and limitations of these measurements.

## Multilingual reading checks on December 27, 2026

Compared with `8eb8171` on Ubuntu Server ARM64 in Parallels using virgl.
Run the [reading sample](../tests/README.md#multilingual-text) to check
whole lines as well as individual letters. Check regular, bold, italic
and bold italic on black and white at 12, 13, 14, 16, 18, 20, 24 and
32 px. The main fonts included DejaVu Sans Mono and Nimbus Mono PS.
Use Fira Code and JetBrains Mono as additional accent controls. Select
Noto Sans CJK and Noto Serif CJK separately for JP, KR, SC and TC.
HK was also checked at 12, 16 and 32 px. These tests use explicit
font settings and leave the default CJK selection unchanged.

- On a 10 px grid at 16 px, a Korean fallback can have a 15 px advance
  in a 20 px space. Center the advance when the grid is wider than an
  em. Keep tight grids unchanged. In the KR captures, measure the center
  of the horizontal ink bounds at more than 24 levels of contrast from
  the background. Across the eight sizes and both families, the mean
  absolute offset fell from 2.40 to 0.38 px for 1,856 isolated samples
  and from 2.45 to 0.50 px for 704 words. The masks matched pixel for
  pixel after translation. Samples included `|한|글|용|홉|안|日|國|`
  and `안녕하세요. 한글을 읽고 있습니다.`.
- In DejaVu Sans Mono, the accent in a styled го́род could move onto
  the next letter. Cache layouts by text and style. Use matching face
  data for glyph IDs and positions. For synthetic styles, reuse the
  regular positions only if the glyphs map one to one to the input.
  Rebuild the layout on a block cursor cache miss, including adjacent
  letters. Cross-font mark attachment remains outside this path.
- Check `Αθήνα Κόσμος ΐΰ` and `παΐδι` at a black/white row boundary.
  In regular DejaVu Sans Mono, the acute above the diaeresis extended
  one pixel into the previous row at 16 px and two at 32 px. In grayscale
  the renderer averages the detached top component into the available
  rows. The remaining pixels keep their original positions. A glyph
  without a clear gap or room for two rows keeps its original mask.
- Nimbus Mono PS at 16 px reported an ascent of 10 px in a 20 px cell.
  Its pipe extended above the row. Moving the common baseline to 15 px
  kept the existing grid and left room for accents and descenders.
- For narrow glyphs, use the existing dark-on-light contrast curve at
  12–32 px in light-hinted grayscale. Keep the extra curve sampling
  at 14–18 px. Extending that sampling gave little visible benefit.
  Applying stronger contrast to wide italic glyphs crowded small
  Traditional Chinese text. Reducing the slant of bold Han at 12–13 px
  made their angle less consistent with adjacent kana and digits.

### Dense bold italic Han at 12–13 px

Check `正在讀取繁體中文檔案` and `轉乘地鐵的旅客請在此站下車` with
Noto Serif CJK TC and HK on both backgrounds. At 12 px the small spaces
inside 體 and 鐵 can look gray even after the usual bold adjustment.
Increasing contrast across the glyph also roughened fine lines.

For light-hinted grayscale, use the existing hairline probe to identify
faces with thin horizontal strokes. When slanting a full-em bold Han
glyph, inspect the corrected mask once on insertion. If at least five
interior samples have coverage above 48/255 and three or more higher-coverage
neighbors in the mask, reduce those samples toward the background.
Measure against the second-lowest of the four neighbors and keep at
least 48/255. This leaves the peaks of thin strokes, the slant, the
advance and the bounds in place. The condition follows glyph geometry
and face metrics across languages.

With the TC and HK 12 px test pages, the total foreground coverage in
the bold italic rows decreased by less than 0.7% on each background.
The change at native size is subtle. Fine details in these characters
still have very little room. These observations concern captured virtual
display pixels. Physical panel filtering and viewing distance can affect
the result.
