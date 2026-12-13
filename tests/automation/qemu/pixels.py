"""Compare two bcon functional runs at the standard QEMU grid."""
import argparse
import json
from pathlib import Path

from PIL import Image, ImageChops

# Exclude only known dynamic content. These coordinates apply to the
# calibrated 10x20 grid at (8, 8), never to another terminal's output.
MASKS = {
    "lazygit": (18, 508, 98, 528),    # short commit hash
    "lazyvim": (948, 728, 998, 748),  # clock
    "zellij": (98, 8, 1008, 28),      # random session name moves following labels
}


def frames(directory):
    path = directory / "bcon"
    data = json.loads((path / "result.json").read_text())
    if data["layout"] != [8, 8, 10, 20] or data["grid"] != [100, 37]:
        raise ValueError(f"unexpected grid in {path}")
    images = {p.stem: p for p in path.glob("*.png") if not p.stem.endswith("-after")}
    return images, data.get("virgl_capture", False)


def check(before, after):
    (a, gpu_before), (b, gpu_after) = frames(before), frames(after)
    if gpu_before != gpu_after:
        raise ValueError("use two virgl captures or two software captures for pixel comparison")
    if not a or not b:
        raise ValueError("both runs must contain captures")
    counts = {"identical": 0, "masked": 0, "review": 0, "failed": 0}
    for name in sorted(a.keys() | b.keys()):
        if name not in a or name not in b:
            print(name, "missing from", before if name not in a else after)
            counts["failed"] += 1
            continue
        with Image.open(a[name]) as old, Image.open(b[name]) as new:
            if old.size != (1024, 768) or new.size != old.size:
                raise ValueError(f"unexpected resolution for {name}")
            diff = ImageChops.difference(old.convert("RGB"), new.convert("RGB"))
        group = name.partition("-")[0]
        if not diff.getbbox():
            counts["identical"] += 1
        elif group == "btop":
            print(name, "review live process and CPU data")
            counts["review"] += 1
        else:
            if group in MASKS:
                diff.paste((0, 0, 0), MASKS[group])
            if box := diff.getbbox():
                print(name, "changed pixels inside", box)
                counts["failed"] += 1
            else:
                print(name, "differences confined to", MASKS[group])
                counts["masked"] += 1
    return counts


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    result = check(args.baseline, args.candidate)
    print(result)
    raise SystemExit(int(result["failed"] > 0))
