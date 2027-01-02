"""Real evdev holds, modesets, rollback and pointer routing at every rotation."""
import subprocess
import tempfile
import time
from pathlib import Path

from run import CACHE, ROOT, machine, wait_for


def send_keys(guest, down, *keys):
    events = [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": key}}}
              for key in keys]
    guest.qmp("input-send-event", events=events)


def chord(guest, letter, duration):
    codes = ("ctrl", "alt", "shift", letter)
    send_keys(guest, True, *codes)
    time.sleep(duration)
    send_keys(guest, False, *reversed(codes))
    time.sleep(.2)


def terminal(guest):
    return guest.shell(f"pgrep -P {guest.pid} -fo 'worker[.]py'").strip()


def dimensions(guest, pid):
    return guest.shell(f"stty size </proc/{int(pid)}/fd/0").strip()


def check(guest):
    def count():
        return int(guest.shell("grep -c 'Display shortcut' bcon.log || true"))

    original = guest.frame().size
    assert original == (1280, 800), original
    guest.shell("grep -Fq 'Selected Virtual-1 (current, rotation' bcon.log")
    pid = terminal(guest)
    grid = dimensions(guest, pid)
    for letter in "prs":
        chord(guest, letter, .12)
    time.sleep(2.1)
    assert count() == 0
    chord(guest, "p", 2.4)
    assert count() == 1 and guest.frame().size == original
    for iteration in range(2):
        chord(guest, "s", 3)
        wait_for("safe mode", lambda: guest.frame().size != original, 6)
        guest.health()
        w, h = guest.frame().size
        assert w * h <= original[0] * original[1]
        assert dimensions(guest, pid) == f"{(h - 16) // 20} {(w - 16) // 10}"
        print("safe", guest.rotation, guest.frame("safe").size, flush=True)
        assert count() == 2 + 2 * iteration
        chord(guest, "r", 2.5)
        wait_for("restore", lambda: guest.frame().size == original, 6)
        assert count() == 3 + 2 * iteration
        guest.ready("restored")
        assert dimensions(guest, pid) == grid
        guest.health()
    for case in ("vt", "input", "geometry", "mouse"):
        guest.case(case)
        print("PASS", guest.rotation, case, flush=True)


def connectors(guest, outputs=2):
    # Force connector detection only inside this disposable VM. Verify which
    # CRTC is driving a framebuffer independently of bcon's own logs.
    def cable(index, state):
        guest.shell(f"echo {state} | sudo tee /sys/class/drm/card0-Virtual-{index}/status"
                    " && echo change | sudo tee /sys/class/drm/card0/uevent")
        time.sleep(.4)

    def active(index):
        def matches():
            lines = guest.shell("sudo grep '^[[:space:]]active=' /sys/kernel/debug/dri/0/state")
            return [line.strip() for line in lines.splitlines()] == [
                f"active={int(index == n)}" for n in range(1, outputs + 1)]
        wait_for(f"active CRTC {index}", matches, 6)
        guest.health()

    def logged(msg, n=1):
        return int(guest.shell(f"grep -c '{msg}' bcon.log || true")) >= n

    return cable, active, logged


def routing(guest):
    cable, active, logged = connectors(guest)
    active(1)
    pid = terminal(guest)
    grid = dimensions(guest, pid)
    cable(2, "on")
    active(1)
    guest.shell("echo events > pending && mv pending request && "
                "timeout 5 sh -c 'until test -e events.ready; do sleep .1; done'")
    guest.pointer(103, 98, "right")
    chord(guest, "p", 2.5)
    active(2)
    assert logged("Waiting for display confirmation")
    assert dimensions(guest, pid) == grid
    guest.pointer(103, 98, "right", False)
    guest.key("ret")
    time.sleep(.25)
    assert not logged("Display confirmed")
    # A reconnect invalidates the old timing, but Esc must still find the port.
    cable(1, "off")
    cable(1, "detect")
    guest.key("esc")
    active(1)
    guest.key("ret")
    guest.shell("timeout 5 sh -c 'until test -e events.done; do sleep .1; done'")
    reports = guest.shell("cat events.received")
    assert reports == "\033[<2;10;5M\033[<2;10;5m", repr(reports)
    guest.ready("cancelled")
    chord(guest, "p", 2.5)
    active(2)
    wait_for("timeout rollback", lambda: logged("Display reverted", 2), 18)
    active(1)
    chord(guest, "p", 2.5)
    active(2)
    guest.key("f12")
    wait_for("confirmed", lambda: logged("Display confirmed"), 5)
    assert dimensions(guest, pid) != grid
    chord(guest, "r", 2.5)
    active(1)
    assert dimensions(guest, pid) == grid
    guest.ready("returned")
    cable(1, "off")
    active(2)
    cable(2, "off")
    wait_for("disconnected", lambda: logged("No usable display"), 5)
    guest.health()
    cable(1, "detect")
    active(1)
    guest.ready("reconnected")
    guest.case("input")
    print("PASS two outputs, cancel, timeout, confirm, disconnect, reconnect", flush=True)


def login_without_monitor(guest):
    # Only in the disposable VM. Keep the VT available while no cable is attached.
    subprocess.run(["strip", "-o", guest.tmp / "bcon", ROOT / "target/debug/bcon"], check=True)
    guest.shell("cat >bcon && chmod +x bcon", (guest.tmp / "bcon").read_bytes())
    guest.shell("echo off | sudo tee /sys/class/drm/card0-Virtual-1/status")
    guest.shell("sudo systemd-run --unit=bcon-test -p StandardInput=tty -p TTYPath=/dev/tty3 "
                "-p StandardError=journal --setenv=BCON_LOGIN_CONSOLE=1 --setenv=BCON_BACKEND=vt "
                "--setenv=RUST_LOG=info /home/tester/bcon")

    def journal():
        return guest.shell("sudo journalctl -u bcon-test --no-pager | tee bcon.log")

    wait_for("no monitor", lambda: "Waiting for a monitor" in journal(), 10)
    guest.shell("echo detect | sudo tee /sys/class/drm/card0-Virtual-1/status && sudo chvt 3")
    wait_for("login startup", lambda: "Phase 1 complete (display active)" in journal(), 15)
    assert "Selected Virtual-1 (auto, rotation" in journal()
    guest.expect("login", lambda im: im.crop((8, 68, 160, 85)).getbbox() is not None)
    guest.shell("sudo systemctl stop bcon-test")
    print("PASS login boot without display and reattach", flush=True)


def check_4k(guest):
    # The pinned font has 14x30 cells at 24px and 10x20 at 16px.
    # Read the PTY as well as the scanout, including after the user zooms.
    guest.upload(calibrate=False)
    pid = terminal(guest)
    original = (3840, 2160)
    assert guest.frame("4k").size == original
    grid = dimensions(guest, pid)
    assert grid == "71 273", grid
    for zoom in (False, True):
        if zoom:
            guest.key("ctrl", "equal")
            wait_for("zoom at 4K", lambda: dimensions(guest, pid) != grid, 5)
        before = dimensions(guest, pid)
        chord(guest, "s", 3)
        wait_for("leave 4K", lambda: guest.frame().size != original, 8)
        w, h = guest.frame(f"safe-{zoom}").size
        safe = dimensions(guest, pid)
        expected = f"{(h - 16) // 20} {(w - 16) // 10}"
        if zoom:
            guest.key("ctrl", "0")
            wait_for("reset at safe resolution", lambda: dimensions(guest, pid) == expected, 5)
            assert safe != expected, (safe, expected)
            guest.key("ctrl", "equal")
            wait_for("zoom at safe resolution", lambda: dimensions(guest, pid) == safe, 5)
            time.sleep(.3)  # Release Ctrl before the next display chord.
        else:
            assert safe == expected, (safe, expected)
        chord(guest, "r", 3)
        wait_for("return to 4K", lambda: guest.frame().size == original, 8)
        guest.ready(f"restored-{zoom}")
        assert dimensions(guest, pid) == before
        guest.health()
        print("PASS 4K", before, (w, h), safe, "zoom", zoom, flush=True)


def main():
    subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="display-", dir=CACHE))
    print(folder, flush=True)
    large = folder / "4k"
    large.mkdir()
    with machine(large, display=(3840, 2160)) as guest:
        check_4k(guest)
    boot = folder / "boot"
    boot.mkdir()
    with machine(boot) as guest:
        login_without_monitor(guest)
    dual = folder / "dual"
    dual.mkdir()
    with machine(dual, display=(768, 1024), outputs=2) as guest:
        guest.rotation = 90
        guest.shell("printf '\\n[display]\\nrotation = 90\\nauto_switch = false\\n' >>.config/bcon/config.toml")
        guest.upload()
        routing(guest)
    for degrees in (0, 90, 180, 270):
        path = folder / str(degrees)
        path.mkdir()
        size = (800, 1280) if degrees in (90, 270) else (1280, 800)
        with machine(path, display=size) as guest:
            guest.rotation = degrees
            guest.shell(f"printf '\\n[display]\\nrotation = {degrees}\\n' >>.config/bcon/config.toml")
            guest.upload()
            check(guest)


if __name__ == "__main__":
    main()
