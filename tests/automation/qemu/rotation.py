"""Exercise the same logical grid on portrait and inverted virtual displays."""
import subprocess
import tempfile
from pathlib import Path

from PIL import Image, ImageChops

from run import CACHE, ROOT, machine


def compare_frames(reference, candidate):
    for name in ("alphabet", "geometry", "unicode", "wide-cursor", "wide-cursor-pending", "wide-cursor-restored",
                 "sixel", "kitty", "ime-preedit", "ime-conversion", "ime-segment-first",
                 "ime-segment-next", "ime-segment-back", "ime-cancel", "ime-emoji",
                 "ime-flag-page", "ime-flag-selected", "video", "video-next", "video-return",
                 "mouse-select",
                 "split-search", "split-clear", "split-preedit", "split-candidates"):
        with Image.open(reference / f"{name}.png") as a, Image.open(candidate / f"{name}.png") as b:
            if a.size != b.size:
                raise AssertionError(f"{name} size changed from {a.size} to {b.size}")
            diff = ImageChops.difference(a.convert("RGB"), b.convert("RGB"))
        compare_pixels(name, diff, candidate.name)


def compare_pixels(name, diff, degrees):
    # A scaled color bitmap may round a channel up or down by one.
    # Restrict this to the individual scaled glyphs, never candidate labels.
    boxes = {
        # Grinning face, Japanese flag and heart on line two, joined emoji on line four.
        "unicode": [(8, 28, 28, 48), (38, 28, 58, 48), (68, 28, 88, 48), (8, 68, 28, 88)],
        "wide-cursor": [(8, 68, 28, 88)],
        "wide-cursor-pending": [(8, 68, 28, 88)],
        "wide-cursor-restored": [(8, 68, 28, 88)],
        "ime-emoji": [(78, 8, 98, 28), (126, 132, 146, 152), (126, 156, 146, 176)],
    }
    if name in ("ime-flag-page", "ime-flag-selected"):
        # Inline flag and the seven flag candidates on the second page.
        boxes[name] = [(78, 8, 98, 28)] + [(126, y, 146, y + 20) for y in range(36, 181, 24)]
    for box in boxes.get(name, ()):
        if all(peak <= 1 for _, peak in diff.crop(box).getextrema()):
            diff.paste((0, 0, 0), box)
    if bounds := diff.getbbox():
        raise AssertionError(f"{degrees} degrees changed {name} inside {bounds}")


def main():
    subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="rotation-", dir=CACHE))
    print(folder, flush=True)
    for degrees in (0, 90, 180, 270):
        path = folder / str(degrees)
        path.mkdir()
        size = (1024, 768) if degrees in (0, 180) else (768, 1024)
        with machine(path, display=size) as guest:
            guest.rotation = degrees
            guest.shell(f"printf '\\n[display]\\nrotation = {degrees}\\n' >>.config/bcon/config.toml")
            guest.upload()
            # Committing the flag can change later Mozc predictions for Japanese. Run it last.
            for case in ("input", "geometry", "unicode", "wide-cursor", "sixel", "kitty", "ime", "video", "mouse", "split-load", "ime-flag"):
                guest.case(case)
                print("PASS", degrees, case, flush=True)
        if degrees:
            compare_frames(folder / "0", path)
            print("PASS", degrees, "pixels", flush=True)


if __name__ == "__main__":
    main()
