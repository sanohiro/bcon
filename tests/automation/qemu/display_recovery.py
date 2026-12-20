"""Regression tests for interrupted previews and input across display changes."""
import subprocess
import tempfile
import time
from pathlib import Path

from display import chord, connectors, dimensions, send_keys, terminal
from run import CACHE, ROOT, has_color, machine, wait_for


def events(guest):
    guest.shell("echo events > pending && mv pending request && "
                "timeout 5 sh -c 'until test -e events.ready; do sleep .1; done'")


def received(guest):
    guest.key("ret")
    guest.shell("timeout 5 sh -c 'until test -e events.done; do sleep .1; done'")
    return guest.shell("cat events.received")


def three_outputs(guest):
    cable, active, logged = connectors(guest, 3)
    active(1)
    cable(2, "on")
    cable(3, "on")
    guest.shell("echo 'display_next = [\"f12\"]' >> .config/bcon/config.toml")
    wait_for("reload", lambda: logged("Config reload complete"), 5)

    def preview(index):
        send_keys(guest, True, "f12")
        time.sleep(2.5)
        send_keys(guest, False, "f12")
        active(index)

    preview(2)
    guest.key("f12")
    wait_for("short F12 confirms", lambda: logged("Display confirmed"), 5)
    preview(3)
    cable(3, "off")
    active(2)
    assert logged("Display reverted")


def history(guest):
    cable, active, logged = connectors(guest)
    cable(2, "on")
    original = guest.frame().size
    chord(guest, "s", 2.5)
    safe = guest.frame().size
    assert safe != original
    events(guest)
    guest.keys("ctrl+shift+n")
    guest.expect("panel", lambda im: im.crop((im.width - 170, 250, im.width - 70, 350)).getbbox() is not None)
    time.sleep(.2)
    chord(guest, "p", 2.5)
    active(2)
    wait_for("automatic rollback", lambda: logged("Display reverted"), 18)
    active(1)
    assert guest.frame().size == safe and logged("safe=true", 2)
    # First click dismisses the panel. The next must reach the application
    # without another key press to clear stale Ctrl/Shift state.
    guest.words("rollback", "events")
    for x in (113, 123):
        guest.pointer(x, 98, "left")
        guest.pointer(x, 98, "left", False)
    assert received(guest) == "\033[<0;12;5M\033[<0;12;5m"
    chord(guest, "r", 2.5)
    assert guest.frame().size == original


def invisible_input(guest):
    cable, active, logged = connectors(guest)
    events(guest)
    cable(1, "off")
    wait_for("disconnected", lambda: logged("No usable display"), 5)
    # Queue both input and the reconnect before bcon gets another timeslice.
    guest.shell(f"kill -STOP {int(guest.pid)}")
    try:
        guest.keys("b c")
        guest.pointer(103, 98, "left")
        guest.pointer(103, 98, "left", False)
        cable(1, "detect")
    finally:
        guest.shell(f"kill -CONT {int(guest.pid)}")
    wait_for("reconnected", lambda: logged("Display active"), 5)
    active(1)
    guest.words("reconnected", "events")
    guest.key("d")
    assert received(guest) == "d"


def burst_hotplug(guest):
    assert guest.qmp("query-kvm")["enabled"]
    _, active, _ = connectors(guest)
    active(1)
    events(guest)
    guest.shell("sudo chvt 3")
    # Several connector changes while the terminal does not own the VT.
    guest.shell("""sudo sh -ec '
cd /sys/class/drm
for i in $(seq 1 16); do
    echo off >card0-Virtual-1/status
    echo on >card0-Virtual-2/status
    echo change >card0/uevent
    echo detect >card0-Virtual-1/status
    echo off >card0-Virtual-2/status
    echo change >card0/uevent
done
echo on >card0-Virtual-2/status
echo off >card0-Virtual-1/status
echo change >card0/uevent'""")
    guest.shell("sudo chvt 2")
    active(2)
    # The second virtual connector advertises 1024x768. Absolute tablet
    # coordinates must be scaled against its size after the modeset.
    guest.display = (1024, 768)
    guest.pointer(103, 98, "left")
    guest.pointer(103, 98, "left", False)
    guest.key("d")
    data = received(guest)
    assert data == "\033[<0;10;5M\033[<0;10;5md", repr(data)


def stale_frame(guest):
    cable, _, logged = connectors(guest)
    pid = terminal(guest)
    original = dimensions(guest, pid)

    def emit(data):
        guest.shell(f"cat >/proc/{int(pid)}/fd/0", data.encode())

    guest.keys("ctrl+shift+ret")
    wait_for("split", lambda: dimensions(guest, pid) != original, 5)
    emit("\033[2J\033[H\033[48;2;233;11;98m" + "OLD SCREEN " * 30 + "\033[0m")
    old = (233, 11, 98)
    new = (5, 121, 237)
    guest.expect("old", lambda im: has_color(im, old, 2000))
    guest.key("ctrl", "d")
    wait_for("unsplit", lambda: dimensions(guest, pid) == original, 5)
    emit("\033[2J\033[H\033[48;2;5;121;237m" + "NEW SCREEN " * 3 + "\033[0m")
    guest.expect("new", lambda im: has_color(im, new, 1000) and not has_color(im, old, 100))
    def allocations():
        return int(guest.shell("grep -c 'FBO created:' bcon.log || true"))

    before = allocations()
    assert before > 0, "split did not allocate a retained frame"
    cable(1, "off")
    wait_for("disconnected", lambda: logged("No usable display"), 5)
    # Defer normal presentation for one synchronized update to expose the
    # first buffer committed during recovery.
    emit("\033[?2026h")
    time.sleep(.05)
    guest.shell("echo detect | sudo tee /sys/class/drm/card0-Virtual-1/status && "
                "echo change | sudo tee /sys/class/drm/card0/uevent")
    for i in range(7):
        assert not has_color(guest.frame(f"transition-{i}"), old, 100)
        time.sleep(.03)
    emit("\033[?2026l")
    guest.expect("final", lambda im: has_color(im, new, 1000))
    # Force a retained draw even if the first single-pane frame was direct.
    guest.keys("ctrl+shift+ret")
    wait_for("split after recovery", lambda: dimensions(guest, pid) != original, 5)
    guest.expect("retained", lambda im: has_color(im, new, 1000) and not has_color(im, old, 100))
    assert allocations() == before, "same-size recovery allocated another framebuffer"


def main():
    subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="display-recovery-", dir=CACHE))
    print(folder, flush=True)
    for test in (burst_hotplug, invisible_input, history, three_outputs, stale_frame):
        case = folder / test.__name__
        case.mkdir()
        with machine(case, display=(1280, 800), outputs=3 if test == three_outputs else 2) as guest:
            guest.upload()
            test(guest)
            guest.health()
            print("PASS", test.__name__, flush=True)


if __name__ == "__main__":
    main()
