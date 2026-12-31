# Kitty Graphics Protocol — Implementation Status

Tracking bcon's implementation of the [Kitty Graphics Protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) compared to other terminals.

Last updated: 2026-12-19

## Transfer Modes

| Mode | Key | bcon | kitty | Ghostty | WezTerm |
|------|-----|------|-------|---------|---------|
| Direct (base64 inline) | `t=d` | Yes | Yes | Yes | Yes |
| File path | `t=f` | Yes | Yes | Yes | Yes |
| Temporary file | `t=t` | Yes | Yes | Yes | Yes |
| Shared memory | `t=s` | Yes | Yes | Yes | Yes |
| Partial read (size/offset) | `S`, `O` | Yes | Yes | ? | ? |

All four transfer modes work by default after a regular user signs in on the systemd console. [Image transfer permissions](permissions.md)

Files and shared memory objects must be regular files of at most 256 MiB each. Use `O` for the offset and `S` for the byte count. For uncompressed raw shared memory frames without `S`, bcon reads the bytes required by the dimensions and format and skips unused capacity. Probes, explicit byte counts and regular files still require an exact raw layout. Compressed transfers from files and shared memory must match it after decompression.

- **Files (`t=f`)** are kept. With `allow_kitty_remote = false`, the file must belong to the user and be in a private directory owned by that user under `/tmp`, `/dev/shm` or `/run/user/<uid>`.
- **Temporary files (`t=t`)** are eligible for removal after reading only if they belong to the user, reside under one of those temporary directories and have `tty-graphics-protocol` in the path.
- **Shared memory objects (`t=s`)** must belong to the user. bcon unlinks the name after reading.

Up to eight file reads can run at once across all panes. Only the requesting pane waits, for up to five seconds.

## Actions

| Action | Key | bcon | kitty | Ghostty | WezTerm |
|--------|-----|------|-------|---------|---------|
| Transmit only | `a=t` | Yes | Yes | Yes | Yes |
| Transmit & display | `a=T` | Yes | Yes | Yes | Yes |
| Display (put) | `a=p` | Yes | Yes | Yes | Yes |
| Query | `a=q` | Yes | Yes | Yes | Yes |
| Delete | `a=d` | Yes | Yes | Yes | Partial |
| Frame data | `a=f` | Yes | Yes | No | Yes |
| Animation control | `a=a` | Yes | Yes | No | Partial |
| Compose frames | `a=c` | Yes | Yes | No | Yes |

## Delete Targets (`a=d`)

| Target | Key | bcon | kitty | Ghostty | WezTerm |
|--------|-----|------|-------|---------|---------|
| All visible | `d=a/A` | Yes | Yes | Yes | Yes |
| By image ID | `d=i/I` | Yes | Yes | Yes | Yes |
| By image number | `d=n/N` | Yes | Yes | Yes | No |
| At cursor position | `d=c/C` | Yes | Yes | Yes | No |
| At cell coordinate | `d=p/P` | Yes | Yes | Yes | No |
| By column | `d=x/X` | Yes | Yes | Yes | No |
| By row | `d=y/Y` | Yes | Yes | Yes | No |
| By z-index | `d=z/Z` | Yes | Yes | Yes | No |
| At cell with z-index | `d=q/Q` | Yes | Yes | ? | No |
| By ID range | `d=r/R` | Yes | Yes | Yes | No |
| Animation frames | `d=f/F` | Yes | Yes | Yes | No |

bcon deletes the single frame selected by `r`. Omitting it selects the first frame. An out-of-range number selects the last. With one frame left, d=f leaves the image intact and d=F removes it with its placements.

## Image Management

| Feature | bcon | kitty | Ghostty | WezTerm |
|---------|------|-------|---------|---------|
| Storage model | Texture cache (HashMap) | Out-of-band (verstable hashmap) | Out-of-band (Pin tracking) | Cell-attached |
| Scroll tracking | Yes (absolute row) | Yes (row offset) | Yes (Pin) | Yes (implicit via cells) |
| Z-order | Yes (3 layers: below backgrounds, below text, above text) | Yes (3-pass) | Yes (3-layer) | Yes (z-index sort) |
| Main-screen images kept across the alternate screen | Yes | Yes | Yes | ? |
| Unicode placeholder | Yes (U+10EEEE, full diacritic table, inheritance, aspect fit) | Yes | Yes | No |
| Storage limit | 128 textures | 320MB | 320MB | 320MB |
| Screen clear (`ESC[2J`) clears images | Yes | Yes | Yes | Yes |

## Image Formats

| Format | Key | bcon | kitty | Ghostty | WezTerm |
|--------|-----|------|-------|---------|---------|
| RGBA (32bpp) | `f=32` | Yes | Yes | Yes | Yes |
| RGB (24bpp) | `f=24` | Yes | Yes | Yes | Yes |
| PNG | `f=100` | Yes | Yes | Yes | Yes |
| Indexed color (palette) | `f=8`, `f=16` | Yes | Yes (0.50.0+) | ? | ? |

## Other Features

| Feature | bcon | kitty | Ghostty | WezTerm |
|---------|------|-------|---------|---------|
| Chunked transfer (`m=1`) | Yes | Yes | Yes | Yes |
| zlib compression (`o=z`) | Yes | Yes | Yes | Yes |
| Zstandard compression (`o=s`, `o=p`) | Yes | Yes (unreleased 1.0.0) | No | No |
| Response (`q=0/1/2`) | Yes | Yes | Yes | Yes |
| Cursor movement (`C=0/1`) | Yes | Yes | Yes | Yes |
| Cell offset (`X`, `Y`) | Yes | Yes | Yes | ? |
| Display size (`c`, `r`) | Yes | Yes | Yes | ? |
| Relative placement (`P`, `Q`) | Yes | Yes | Yes | No |
| Placement ids (`p`, replace on reuse) | Yes | Yes | Yes | ? |
| Image numbers (`I`) | Yes | Yes | Yes | ? |
| Feature query (`a=q,e=`) | Yes | Yes (0.50.0+) | ? | ? |
| Usage hints (`N`) | Ignored (allowed by spec) | Yes | ? | ? |

## Text and scrolling

Text writes and partial erases preserve Kitty placements. Use the Kitty delete command or clear the screen with `CSI 2 J` to remove visible images. Within vertical scrolling margins, ordinary placements move with the text and are clipped at the edge. Images spanning a margin stay in place.

`C=1` keeps the cursor in place when displaying the image. The image scrolls with its text and follows it into scrollback.

## Known Limitations

- Z<0 images: text background appears black over image area (LCD subpixel rendering constraint, same behavior as kitty)
- With both `c` and `r` an image is stretched over the cells, as kitty does. The spec text describes letterboxing instead.
- A relative placement cannot use a virtual (Unicode placeholder) placement as its parent (`ENOPARENT`).

## Test Suite

Run the test suite on bcon:

```bash
python3 tests/generate-test-images.py
bash tests/kitty-graphics-test.sh
```

26 tests covering: display, deletion (all targets), scroll tracking, overlay, z-order, cell offset, relative placement, ID range deletion, and click persistence.
