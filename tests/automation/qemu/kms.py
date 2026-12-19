"""Exercise KMS and DMA-BUF only on a disposable guest's virtual displays."""
import argparse
import gzip
from io import BytesIO
import time
from collections import defaultdict
from pathlib import Path
import re
import statistics
import subprocess
import tempfile

from PIL import Image, ImageChops

from run import CACHE, HERE, ROOT, machine, unit_binary, wait_for


def summarize(log):
    samples = defaultdict(list)
    for line in log.splitlines():
        if line.startswith("sample "):
            _, name, submit, complete = line.split()
            samples[name].append((int(submit), int(complete)))
        else:
            print(line, flush=True)
    for name, values in samples.items():
        submit, complete = zip(*values)
        print(name, len(values), "samples, median submit", statistics.median(submit),
              "us, median completion", statistics.median(complete), "us", flush=True)
    for name in ("cell-full", "cell-clip"):
        if name in samples:
            values = sorted(t for _, t in samples[name])
            print(name, "completion p95", values[int(len(values) * .95)], "us", flush=True)
    if not log.endswith("done\n"):
        raise RuntimeError("Incomplete KMS probe")


def terminal_layers(state):
    """Return active primary and overlay IDs, excluding the hardware cursor."""
    result = {}
    for plane in re.split(r"(?m)^plane\[", state)[1:]:
        fb = re.search(r"\n\s*fb=(\d+)", plane)
        size = re.search(r"\n\s*crtc-pos=(\d+x\d+)\+", plane)
        if not fb or fb[1] == "0" or not size or size[1] not in ("1024x768", "1000x500"):
            continue
        result[int(plane.split("]")[0])] = int(fb[1])
    return [result[k] for k in sorted(result)]


def read_layers(guest, planes):
    """Reconstruct VKMS premultiplied ARGB over XRGB for comparison with GL."""
    def read(fb):
        data = guest.shell(f"sudo ./probe /dev/dri/card1 {fb} | gzip -1", binary=True)
        return Image.frombytes("RGBA", (1024, 768), gzip.decompress(data), "raw", "BGRA")

    base = read(planes[0]).convert("RGB")
    if len(planes) == 1:
        return base
    top = read(planes[1])
    background = Image.composite(Image.new("RGB", base.size), base, top.getchannel("A"))
    return ImageChops.add(top.convert("RGB"), background)


def check_cursor_shapes(guest, directory, layers):
    # This VKMS module exposes a 256px cursor centered at 512,384.
    def cursor():
        state = guest.shell("sudo cat /sys/kernel/debug/dri/1/state")
        if terminal_layers(state) != layers:
            raise AssertionError("OSC 22 changed the video or text plane")
        for plane in re.split(r"(?m)^plane\[", state)[1:]:
            if "crtc-pos=256x256+384+256" in plane:
                return int(re.search(r"\n\s*fb=(\d+)", plane)[1])

    def read(fb):
        data = guest.shell(f"sudo ./probe /dev/dri/card1 {fb} | gzip -1", binary=True)
        return gzip.decompress(data)

    previous = cursor()
    assert previous
    shapes = {"crosshair": read(previous)}
    for i, name in enumerate(("text", "pointer", "wait", "default", "crosshair") * 2):
        guest.shell(f"touch shape-{i}")
        # With a live replacement VKMS allocates the new FB before it
        # releases the previous one. Avoid reading a just-retired ID.
        wait_for(name, lambda: (fb := cursor()) and fb != previous, 5)
        previous = cursor()
        pixels = read(previous)
        image = Image.frombytes("RGBA", (256, 256), pixels, "raw", "BGRA")
        image.save(directory / f"cursor-{i}.png")
        if not image.getbbox() or shapes.setdefault(name, pixels) != pixels:
            raise AssertionError(f"missing or changed cursor artwork for {name}")
    assert len(set(shapes.values())) == 5
    allocations = guest.shell("grep -c 'Allocated cursor shape' bcon.log || true")
    assert int(allocations) == 5, f"{allocations} cursor buffers for five shapes"
    print("PASS cursor shapes, position and stable content planes", flush=True)


def live_terminal(guest, directory):
    # Only inside this disposable guest, after both probes have released DRM.
    # Present VKMS as the first connected card to the normal seat backend.
    guest.shell("sudo mount --bind /dev/dri/card1 /dev/dri/card0")
    guest.shell("cat >bcon", (ROOT / "target/release/bcon").read_bytes())
    guest.shell("cat >worker.py", (HERE / "kms_worker.py").read_bytes())
    guest.shell("cat >mono.ttf", (CACHE / "mono.ttf").read_bytes())
    # Fill most of the real Yazi preview column to cross the scanout threshold.
    preview = BytesIO()
    Image.new("RGB", (360, 680), "red").save(preview, format="PNG")
    guest.shell("cat >colors.png && cp colors.png reverse.png", preview.getvalue())
    guest.shell("bash -s", (HERE / "start.sh").read_bytes())
    # The first modeset discovers planes. An image submitted before that
    # is correctly composited by GL and has no reason to be repainted.
    wait_for("VKMS plane discovery", lambda: "Hardware cursor enabled" in guest.shell("cat bcon.log"), 10)
    previous = []
    pictures = {}
    for i in range(16):
        guest.shell(f"touch go-{i}")

        current = []

        def changed():
            nonlocal current
            state = guest.shell("sudo cat /sys/kernel/debug/dri/1/state")
            planes = terminal_layers(state)
            (directory / f"state-{i}").write_text(state)
            if len(planes) != (1 if i in (9, 14) else 2) or planes == previous:
                return False
            current = planes
            return True

        wait_for(f"VKMS frame {i}", changed, 10)
        if i in (1, 2, 3, 5, 6, 7, 8):
            text = 0 if i < 4 else 1
            same_text = current[text] == previous[text]
            same_video = current[1 - text] == previous[1 - text]
            if same_text != (i in (1, 5, 8)) or same_video != (i in (2, 7)):
                raise AssertionError(f"frame {i} FB IDs {previous} -> {current}")
        if i in (8, 9, 10):
            image = read_layers(guest, current)
            image.save(directory / f"subtitle-{i}.png")
            pictures[i] = image.crop((8, 108, 1008, 608))
        if i == 10:
            expected = pictures[10].copy()
            pair = [current]
        if i >= 11:
            if i == 11:
                if current[1] != previous[1]:
                    raise AssertionError("image edit replaced terminal plane")
                pair.append(current)
            if i in (12, 13) and current != pair[i % 2]:
                raise AssertionError(f"frame {i} did not reuse retired buffer")
            x, y = (982, 493) if i >= 14 else (120 + (i - 11) * 25, 80 + (i - 11) * 9)
            expected.paste((0, 0, 0) if i == 14 else (i, 210, 40), (x, y, x + 18, y + 7))
            actual = read_layers(guest, current).crop((8, 108, 1008, 608))
            actual.save(directory / f"patch-{i}.png")
            diff = ImageChops.difference(actual, expected)
            if diff.getbbox():
                raise AssertionError(f"frame {i} patch mismatch at {diff.getbbox()}")
        previous = current
    # The cursor that forces the GL reference is outside the image.
    diff = ImageChops.difference(pictures[8], pictures[9])
    if diff.getbbox() and max(hi for _, hi in diff.getextrema()) > 1:
        raise AssertionError(f"subtitle differs from GL at {diff.getbbox()}")
    if pictures[10].getcolors(1) != [(500000, (224, 20, 150))]:
        raise AssertionError("stale subtitle or incorrect video color")
    if not ImageChops.difference(pictures[8], pictures[10]).getbbox():
        raise AssertionError("missing subtitle")
    print("PASS bcon independent video and text updates, subtitles and cursor fallback", flush=True)
    check_cursor_shapes(guest, directory, previous)
    guest.shell("touch start-yazi")

    def preview_visible():
        state = guest.shell("sudo cat /sys/kernel/debug/dri/1/state")
        return any("crtc-pos=360x680+" in p and re.search(r"\n\s*fb=[1-9]", p)
                   for p in re.split(r"(?m)^plane\[", state)[1:])

    for action in ("start", "leave", "return"):
        if action == "leave":
            guest.key("j")
        if action == "return":
            guest.key("g")
            guest.key("g")
        visible = action != "leave"
        wait_for(f"Yazi {action}", lambda: bool(preview_visible()) == visible, 10)
        # A following empty synchronized frame used to demote the preview.
        time.sleep(.4)
        if bool(preview_visible()) != visible:
            raise AssertionError(f"unstable preview after Yazi {action}")
    guest.key("q")
    wait_for("Yazi exit", lambda: guest.shell("test -f yazi-done && echo yes || true"), 10)
    print("PASS Yazi Sixel preview survives empty synchronized frames", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--virgl", action="store_true")
    parser.add_argument("--vkms", type=Path, help="VKMS module built for the guest kernel")
    args = parser.parse_args()
    directory = Path(tempfile.mkdtemp(prefix="kms-", dir=CACHE))
    print(directory, flush=True)
    flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "libdrm"], text=True)
    binary = directory / "probe"
    subprocess.run(["cc", "-Wall", "-Wextra", "-O2", HERE / "kms.c", *flags.split(),
                    "-o", binary], check=True)
    if args.vkms:
        subprocess.run(["cargo", "build", "--locked", "--release"], cwd=ROOT, check=True)
        subprocess.run(["strip", "-o", directory / "unit", unit_binary(release=True)], check=True)
    with machine(directory, virgl=args.virgl) as guest:
        guest.shell("touch bcon.log && cat >probe && chmod +x probe", binary.read_bytes())
        devices = ["card0"]
        if args.vkms:
            guest.shell("cat >vkms.ko && sudo modprobe drm_shmem_helper && "
                        "sudo insmod vkms.ko enable_overlay=1 enable_writeback=1",
                        args.vkms.read_bytes())
            devices.append("card1")
            guest.shell("cat >unit && chmod +x unit", (directory / "unit").read_bytes())
            result = guest.shell("sudo timeout 20 ./unit vkms_ --ignored --nocapture --test-threads=1 2>&1 || echo failed")
            (directory / "rust.log").write_text(result)
            if "test result: ok. 2 passed" not in result:
                raise AssertionError(result)
            print("PASS bcon VKMS transitions, terminal reuse and fences", flush=True)
            for line in result.splitlines():
                if "median us:" in line and "KMS " in line:
                    print(line[line.index("KMS "):], flush=True)
        for device in devices:
            log = guest.shell(f"sudo timeout 45 ./probe /dev/dri/{device} 2>&1 || echo failed")
            (directory / f"{device}.log").write_text(log)
            if not log.endswith("done\n"):
                (directory / "kernel.log").write_text(guest.shell("sudo dmesg | tail -200"))
            summarize(log)
        if args.vkms:
            live_terminal(guest, directory)


if __name__ == "__main__":
    main()
