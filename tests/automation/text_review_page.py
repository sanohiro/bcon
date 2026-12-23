"""Build a standalone viewer for matching bcon screenshots in two directories."""

import argparse
import base64
import html
from pathlib import Path
import struct


def png(path):
    data = path.read_bytes()
    if data[:16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR":
        raise ValueError(f"Expected a PNG: {path}")
    return struct.unpack(">II", data[16:24]), base64.b64encode(data).decode("ascii")


def build(before, after, filenames, output):
    options = []
    frames = []
    for index, name in enumerate(filenames):
        if Path(name).name != name or not name.endswith(".png"):
            raise ValueError(f"Expected a PNG filename: {name}")
        size, a = png(before / name)
        other, b = png(after / name)
        if size != other:
            raise ValueError(f"{name} dimensions differ: {size} and {other}")
        options.append(f'<option value="{index}">{html.escape(name)} ({size[0]} × {size[1]})</option>')
        for frame in (a, b):
            frames.append(f'<img hidden alt="bcon" src="data:image/png;base64,{frame}">')
    with output.open("x", encoding="utf-8") as page:
        page.write(HEADER)
        page.writelines(options)
        page.write(CONTROLS)
        page.writelines(frames)
        page.write(SCRIPT)


HEADER = """<!doctype html>
<html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>bcon text review</title>
<style>
body { margin: 1rem; font: 16px system-ui; color: #eef3f7; background: #191e24 }
nav { display: flex; flex-wrap: wrap; gap: .6rem }
button, select { padding: .5rem; font: inherit; color: inherit; background: #303946;
                 border: 1px solid #687583; border-radius: .4rem }
button[aria-pressed=true] { background: #9ae5ce; color: #112c28 }
main { overflow: auto; max-height: 80vh }
img { image-rendering: pixelated; vertical-align: top }
</style>
<nav><select id="scene" aria-label="Screenshot">
"""
CONTROLS = """</select>
<button id="before">Before</button><button id="after">After</button>
<select id="zoom" aria-label="Magnification">
<option value="1">1×</option><option value="4">4×</option><option value="8">8×</option>
</select></nav>
<p>Use ← and → to switch frames. At 1× each image pixel occupies one CSS pixel.</p>
<main>
"""
SCRIPT = """</main>
<script>
const scene = document.getElementById('scene')
const zoom = document.getElementById('zoom')
const frames = document.querySelectorAll('main img')
const buttons = ['before', 'after'].map(id => document.getElementById(id))
let current = null
let side = 0
function show(next) {
  side = next
  if (current) current.hidden = true
  current = frames[2 * Number(scene.value) + side]
  current.hidden = false
  current.style.width = (current.naturalWidth * Number(zoom.value)) + 'px'
  buttons.forEach((button, i) => button.setAttribute('aria-pressed', i === side))
}
buttons.forEach((button, i) => button.onclick = () => show(i))
scene.onchange = zoom.onchange = () => show(side)
document.onkeydown = event => {
  if (event.target.tagName === 'SELECT') return
  if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
    event.preventDefault()
    show(Number(event.key === 'ArrowRight'))
  }
}
window.onload = () => show(0)
</script></html>
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("filenames", nargs="+", help="PNG basenames to include from both directories")
    args = parser.parse_args()
    build(args.before, args.after, args.filenames, args.output)
