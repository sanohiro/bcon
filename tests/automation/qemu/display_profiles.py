"""Exercise per-port selection on virtual connectors without unique monitor IDs."""
from pathlib import Path
import subprocess
import tempfile

from display import chord, connectors, dimensions, terminal
from run import CACHE, ROOT, Guest, machine, wait_for


class ProfileGuest(Guest):
    secondary = False

    def screendump(self):
        if not self.secondary:
            return super().screendump()
        path = self.tmp / "secondary.ppm"
        self.qmp("screendump", filename=str(path), device="bcon_gpu", head=1)
        return path


def startup(guest):
    cable, _, logged = connectors(guest)
    cable(2, "on")
    guest.shell("cat >>.config/bcon/config.toml", b"""
[display]
primary = "Virtual-2"
[display.outputs."Virtual-2"]
rotation = 180
resolution = "1024x768"
""")
    guest.secondary = True
    guest.rotation = 180
    guest.display = (1024, 768)
    guest.upload()
    # fbcon can still drive Virtual-1. Read the second scanout directly.
    assert logged("Selected Virtual-2")
    guest.case("mouse")
    print("PASS primary at startup", flush=True)


def recovery(guest):
    cable, active, logged = connectors(guest)
    guest.shell("cat >>.config/bcon/config.toml", b"""
[display]
primary = "Virtual-2"
resolution = "1280x768@60"
""")
    guest.upload()
    for key, safe in (("s", "true"), ("r", "false")):
        chord(guest, key, 2.5)
        assert logged(f"1280x768 @ 60Hz (rotation 0, safe={safe})")
    print("PASS feature-only restore", flush=True)
    guest.shell("echo serio0 | sudo tee /sys/bus/serio/drivers/atkbd/unbind")
    guest.shell("sudo udevadm settle")
    cable(2, "on")
    active(1)
    assert logged("Monitor connected") and not logged("Waiting for display confirmation")
    print("PASS no keyboard", flush=True)


def check(guest, source, target, automatic):
    guest.rotation = source
    same_size = guest.display == (1024, 768)
    # Exercise a missing per-port resolution and unavailable common mode.
    override = '' if same_size else 'resolution = "1024x768"'
    cable, active, logged = connectors(guest)
    guest.shell("cat >>.config/bcon/config.toml", f'''
[display]
primary = "Virtual-2"
auto_switch = {str(automatic).lower()}
resolution = "123x456"

[display.outputs."Virtual-1"]
resolution = "{guest.display[0]}x{guest.display[1]}"
rotation = {source}

[display.outputs."Virtual-2"]
{override}
rotation = {target}
'''.encode())
    guest.upload()
    pid = terminal(guest)
    grid = dimensions(guest, pid)
    active(1)
    cable(2, "on")
    if not automatic:
        active(1)
        chord(guest, "p", 2.5)
    active(2)
    assert logged("Waiting for display confirmation")
    assert dimensions(guest, pid) == grid
    original = guest.display
    guest.secondary = True
    guest.rotation = target
    guest.display = (1024, 768)
    preview = guest.frame("confirmation")
    w, h = preview.size
    # Four horizontal lines, with the longer port label above the countdown.
    def line(frame, index):
        y = h // 2 + (index - 2) * 28 + 10
        return frame.crop((0, y, w, y + 20)).convert("L")
    lengths = []
    for index in range(4):
        left, _, right, _ = line(preview, index).getbbox()
        lengths.append(right - left)
    assert lengths[0] > lengths[3] > max(lengths[1:3]), lengths
    wait_for("countdown", lambda: line(guest.frame(), 3).tobytes() != line(preview, 3).tobytes(), 4)
    guest.key("esc")
    active(1)
    assert dimensions(guest, pid) == grid
    chord(guest, "p", 2.5)
    active(2)
    assert logged("Waiting for display confirmation", 2)
    guest.key("f12")
    wait_for("confirmed", lambda: logged("Display confirmed"), 5)
    w, h = (768, 1024) if target in (90, 270) else (1024, 768)
    expected = f"{(h - 16) // 20} {(w - 16) // 10}"
    assert dimensions(guest, pid) == expected, (expected, dimensions(guest, pid))
    assert logged(f"1024x768 @") and logged(f"(rotation {target},")
    listing = guest.shell("sudo env BCON_CONFIG=$HOME/.config/bcon/config.toml ./bcon --list-modes")
    (guest.artifacts / "modes.txt").write_text(listing)
    assert "Virtual-2 [primary]" in listing and "Monitor ID:" in listing
    if same_size:
        assert f"resolution=123x456 (common)  rotation={target} (connector)" in listing
        assert "Invalid or unavailable mode, using auto" in listing
    else:
        assert f"resolution=1024x768 (connector)  rotation={target} (connector)" in listing
    guest.ready("destination")
    guest.case("input")
    guest.shell("echo ime > pending && mv pending request && "
                "timeout 5 sh -c 'until test -e ime.ready; do sleep .1; done'")
    guest.compose("ime", (7, 0))
    guest.key("ret")
    guest.shell("timeout 5 sh -c 'until test -e ime.done; do sleep .1; done'")
    assert guest.shell("cat ime.received") == "日本語"
    guest.ready("ime-after")
    guest.case("mouse")
    chord(guest, "r", 2.5)
    guest.secondary = False
    guest.rotation = source
    guest.display = original
    active(1)
    guest.ready("returned")
    assert dimensions(guest, pid) == grid
    guest.case("mouse")
    print("PASS profiles", source, target, "automatic" if automatic else "manual", flush=True)


def main():
    subprocess.run(["cargo", "build", "--locked"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="display-profiles-", dir=CACHE))
    print(folder, flush=True)
    path = folder / "recovery"
    path.mkdir()
    with machine(path, display=(1280, 800), outputs=2) as guest:
        recovery(guest)
    path = folder / "startup"
    path.mkdir()
    with machine(path, display=(1280, 800), outputs=2, guest_cls=ProfileGuest) as guest:
        startup(guest)
    path = folder / "rotation-only"
    path.mkdir()
    with machine(path, display=(1024, 768), outputs=2, guest_cls=ProfileGuest) as guest:
        check(guest, 0, 90, True)
    for source in range(0, 360, 90):
        for target in range(0, 360, 90):
            path = folder / f"{source}-{target}"
            path.mkdir()
            with machine(path, display=(800, 1280) if source in (90, 270) else (1280, 800), outputs=2, guest_cls=ProfileGuest) as guest:
                check(guest, source, target, source != target)


if __name__ == "__main__":
    main()
