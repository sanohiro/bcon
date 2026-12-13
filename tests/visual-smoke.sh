#!/usr/bin/env bash
# Interactive rendering check. Run inside bcon and capture each numbered screen.
set -eu

if [[ ${1:-} == --help ]]; then
    printf 'Usage: bash tests/visual-smoke.sh\nRun inside bcon. Enter=OK, n=NG, s=skip, q=quit. Results: ~/bcon-visual-*.log\n'
    exit 0
fi
if [[ ! -t 0 || ! -t 1 ]]; then
    printf 'Run this test inside bcon.\n' >&2
    exit 1
fi
command -v python3 >/dev/null || { printf 'This test requires python3.\n' >&2; exit 1; }

tmp_dir=$(mktemp -d)
image_path=$tmp_dir/check.png
log_path=$(mktemp "$HOME/bcon-visual-$(date +%Y%m%d-%H%M%S)-XXXXXX.log")
printf 'START %s TERM=%s TERM_PROGRAM=%s\n' "$(date -Is)" "${TERM:-}" "${TERM_PROGRAM:-}" > "$log_path"
bad=()
skipped=()
passed=()
completed=false
in_alternate=false
title=''

cleanup() {
    local status=$?
    if $in_alternate; then printf '\033[?1049l'; fi
    printf '\033_Ga=d,d=A,q=2\033\\\033[0m\033[?25h'
    rm -rf -- "$tmp_dir"
    printf 'END completed=%s exit=%s OK=%s NG=%s SKIP=%s\n' "$completed" "$status" "${#passed[@]}" "${#bad[@]}" "${#skipped[@]}" >> "$log_path"
    printf '\nResults (10 checks)  Passed %s / Failed %s / Skipped %s\nLog file   %s\n' "${#passed[@]}" "${#bad[@]}" "${#skipped[@]}" "$log_path"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

python3 - "$image_path" <<'PY'
import struct
import sys
import zlib

width = height = 96
rows = []
for y in range(height):
    row = bytearray([0])
    for x in range(width):
        if x < 48 and y < 48:
            rgb = (255, 40, 40)
        elif x >= 48 and y < 48:
            rgb = (40, 220, 60)
        elif x < 48:
            rgb = (40, 90, 255)
        else:
            rgb = (255, 220, 30)
        row.extend(rgb)
    rows.append(row)

def chunk(kind, data):
    body = kind + data
    return struct.pack('>I', len(data)) + body + struct.pack('>I', zlib.crc32(body))

with open(sys.argv[1], 'wb') as output:
    output.write(b'\x89PNG\r\n\x1a\n')
    output.write(chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)))
    output.write(chunk(b'IDAT', zlib.compress(b''.join(rows))))
    output.write(chunk(b'IEND', b''))
PY

page() {
    title=$2
    printf '\033_Ga=d,d=A,q=2\033\\\033[0m\033[2J\033[H'
    printf 'bcon rendering check %s/10 — %s\n' "$1" "$2"
    printf '%s\n\n' '────────────────────────────────────────'
}

check() {
    local answer result note=''
    while true; do
        printf '\nTake a screenshot if needed. Enter to pass, n to fail, s to skip, q to quit > '
        IFS= read -r answer </dev/tty || answer=q
        case "$answer" in
            '') passed+=("$1"); result=OK; break ;;
            n|N) bad+=("$1"); result=NG
                printf 'Describe the issue (optional)> '
                IFS= read -r note </dev/tty || note=''
                break ;;
            s|S) skipped+=("$1"); result=SKIP; break ;;
            q|Q) printf '%s QUIT %s\n' "$1" "$title" >> "$log_path"; return 1 ;;
        esac
    done
    printf '%s %s %s %s\n' "$1" "$result" "$title" "$note" >> "$log_path"
    return 0
}

page 1 'Text and cell widths'
printf 'ASCII: ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789\n'
printf 'Japanese   こんにちは、世界。漢字・かな・カナ\n'
printf 'Mixed widths   |A|あ|B|界|C|  Check the vertical bars for alignment.\n'
printf 'Combining marks   e\u0301 / é    Symbols   ┌─┬─┐ │ └─┘\n'
printf 'Emoji   😀 🚀 🎉 ❤️ 🇯🇵  Check the glyphs and their widths.\n'
printf 'Look for clipping, overlap or garbled text.\n'
check 1 || exit 0

page 2 'Colors and text attributes'
printf 'Normal  \033[1mBold\033[22m  \033[3mItalic\033[23m  \033[4mUnderline\033[24m  \033[9mStrikethrough\033[29m\n'
printf '\033[7mReverse\033[27m  \033[2mDim\033[22m\n'
printf 'ANSI: '
for color in {0..7}; do printf '\033[4%sm  %s  \033[0m' "$color" "$color"; done
printf '\n256 colors   '
for color in {16..27}; do printf '\033[48;5;%sm  \033[0m' "$color"; done
printf '\n24bit: '
for step in {0..23}; do
    red=$((step * 255 / 23))
    blue=$((255 - red))
    printf '\033[48;2;%s;40;%sm  \033[0m' "$red" "$blue"
done
printf '\nCheck that the text styles and color gradients are visible.\n'
check 2 || exit 0

page 3 'Positioning and box drawing'
printf 'Check that the corners meet and the text fits inside the box.\n\n'
printf '┌──────────────────────────────┐\n'
printf '│ %-28s │\n' 'left       center      right'
printf '│ %-28s │\n' '1234567890 ABCDEFGHIJKLMNO'
printf '└──────────────────────────────┘\n\n'
printf 'Check that X appears at the right edge of the next line.\n'
cols=$(tput cols 2>/dev/null || printf 80)
if (( cols > 20 )); then
    printf '%*s' "$cols" X
    printf '\n'
fi
printf 'Check the final X and the line below it.\n'
check 3 || exit 0

page 4 'Scrolling'
printf 'After scrolling, check that lines 51 through 60 appear in order.\n'
for number in {1..60}; do printf 'Line %02d  ABC 日本語 123\n' "$number"; done
check 4 || exit 0

page 5 'Sixel graphics'
if command -v img2sixel >/dev/null 2>&1; then
    printf 'Look for a square with red, green, blue and yellow quadrants.\n\n'
    if img2sixel "$image_path"; then
        check 5 || exit 0
    else
        bad+=(5)
        printf '5 NG Sixel encoder failed\n' >> "$log_path"
    fi
else
    printf 'Skipping this check because img2sixel is missing.\n'
    skipped+=(5)
    printf '5 SKIP img2sixel unavailable\n' >> "$log_path"
fi

page 6 'Kitty graphics (chunked transfer)'
printf 'Check for red and green on top, blue and yellow below.\n\n'
# Force multiple chunks even for this small PNG; omit m on the final chunk.
python3 - "$image_path" <<'PY'
import base64
import pathlib
import sys
data = base64.b64encode(pathlib.Path(sys.argv[1]).read_bytes())
for offset in range(0, len(data), 64):
    params = 'a=T,t=d,f=100,q=2' if offset == 0 else ''
    if offset + 64 < len(data):
        params += ',m=1' if params else 'm=1'
    sys.stdout.buffer.write(b'\x1b_G' + params.encode() + b';' + data[offset:offset + 64] + b'\x1b\\')
PY
check 6 || exit 0

page 7 'Kitty graphics (file transfer)'
printf 'Look for the same four-color square. This uses the transfer method used by casty.\n\n'
encoded_path=$(printf '%s' "$image_path" | base64 -w0)
printf '\033_Ga=T,t=f,f=100,q=2;%s\033\\' "$encoded_path"
printf '\n'
check 7 || exit 0

page 8 'Partial updates and stale pixels (about 3 seconds)'
printf 'The fixed row should stay still. Check the right edge for stale text or color.\n'
printf '\033[6;1HFixed row   ABC 日本語 ──────────'
for frame in {1..24}; do
    printf '\033[8;1H\033[2K'
    if (( frame % 2 )); then
        printf '\033[44;97mLong row ABCDEFGHIJKLMNOPQRSTUVWXYZ 日本語\033[0m'
    else
        printf '\033[41;97mShort row\033[0m'
    fi
    sleep 0.12
done
printf '\033[10;1H'
check 8 || exit 0

page 9 'Returning from the alternate screen'
printf 'This text and the heading should reappear when you return.\n'
printf 'Press Enter to open the alternate screen > '
IFS= read -r _ </dev/tty || exit 0
in_alternate=true
printf '\033[?1049h\033[2J\033[HAlternate screen. Press Enter to return > '
IFS= read -r _ </dev/tty || exit 0
printf '\033[?1049l'
in_alternate=false
check 9 || exit 0

page 10 'Cursor and VT switching'
printf 'Check that the moving cursor leaves the black and white text intact.\n'
printf 'Switch to another VT, then return and check that the display is restored.\n'
printf '\033[6;1H\033[47;30mABCD日本語0123456789\033[0m\033[?25h'
for column in 1 2 3 4 5 7 9 11 12 13 12 11 9 7 5 4 3 2 1; do
    printf '\033[6;%sH' "$column"
    sleep 0.15
done
printf '\033[8;1H'
check 10 || exit 0

completed=true
printf '\033_Ga=d,d=A,q=2\033\\\033[2J\033[H'
printf 'Finished with %s failures and %s skipped checks.\n' "${#bad[@]}" "${#skipped[@]}"
if (( ${#bad[@]} )); then printf 'Failed  %s\n' "${bad[*]}"; fi
if (( ${#skipped[@]} )); then printf 'Skipped   %s\n' "${skipped[*]}"; fi
printf 'Share screenshots and the numbers of any failed checks.\n'
