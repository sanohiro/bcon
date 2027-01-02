"""Exercise real guest suspend with a static rootless console and another VT."""
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

from package_guest import authenticate_getty
from run import CACHE, ROOT, machine, wait_for


def suspend(guest, mode, index):
    if mode == "s2idle":
        guest.shell("echo +7 | sudo tee /sys/class/rtc/rtc0/wakealarm")
    guest.shell(f"echo {mode} | sudo tee /sys/power/mem_sleep && sudo systemd-run --quiet --on-active=1s --timer-property=AccuracySec=50ms systemctl suspend")
    if mode == "deep":
        wait_for("guest ACPI S3", lambda: guest.qmp("query-status")["status"] == "suspended", 15)
        time.sleep(2)
        guest.qmp("system_wakeup")
    else:
        # s2idle keeps the VCPUs running. An ACPI button wakes the guest.
        wait_for("guest s2idle", lambda: b"PM: suspend entry (s2idle)" in
                 (guest.artifacts / "serial.log").read_bytes(), 10)
        time.sleep(4)
        guest.qmp("system_powerdown")
    time.sleep(2)
    if mode == "s2idle":
        guest.shell("echo 0 | sudo tee /sys/class/rtc/rtc0/wakealarm", timeout=15)
    log = guest.shell("sudo dmesg | grep 'PM: suspend '", timeout=15)
    (guest.artifacts / f"{index}-{mode}.log").write_text(log)
    assert log.count("suspend exit") == index + 1 and log.split("suspend entry")[-1].startswith(f" ({mode})"), log


def content(image):
    # On resume Bochs may switch to the software cursor. Normalize only
    # the complete outlined crosshair on the fixture's solid background.
    x, y = image.width // 2, image.height // 2
    box = (x - 6, y - 6, x + 7, y + 7)
    green = (20, 170, 80)
    def pixel(dx, dy):
        if min(dx, dy) <= 1 and max(dx, dy) <= 5:
            return (255, 255, 255)
        return (0, 0, 0) if min(dx, dy) <= 2 else green

    cursor = bytes(c for j in range(-6, 7) for i in range(-6, 7) for c in pixel(abs(i), abs(j)))
    if image.crop(box).tobytes() == cursor:
        image.paste(green, box)
    return image.tobytes()


def check(guest, away):
    assert guest.qmp("query-kvm")["enabled"]
    subprocess.run(["strip", "-o", guest.tmp / "bcon", ROOT / "target/debug/bcon"], check=True)
    guest.shell("sudo install -Dm755 /dev/stdin /usr/local/bin/bcon", (guest.tmp / "bcon").read_bytes())
    password = secrets.token_hex(10)
    guest.shell("sudo chpasswd", f"tester:{password}\n".encode())
    guest.shell(r"""set -e
cat >.bash_profile <<'EOF'
[[ $- == *i* ]] || return
if [[ $(tty) == /dev/tty2 ]]; then
    export SHELL=/bin/bash RUST_LOG=info
    exec /usr/local/bin/bcon 2>bcon.log
fi
printf '\033[?25l\033[48;2;20;170;80m\033[2J\033[HSTATIC'
while IFS= read -rsn1 k; do printf %s "$k" >>keys; done
EOF
cp .bash_profile .bashrc
sudo systemctl restart getty@tty2
sudo chvt 2""")
    authenticate_getty(guest, password)
    guest.expect("before", lambda im: im.getpixel((200, 200)) == (20, 170, 80))
    # A USB tablet reports its last absolute position on resume. Set it
    # explicitly so its initial (0, 0) report cannot obscure the comparison.
    guest.qmp("input-send-event", events=[
        {"type": "abs", "data": {"axis": axis, "value": 16384}} for axis in ("x", "y")
    ])
    guest.expect("centered", lambda im: im.getpixel((im.width // 2, im.height // 2)) == (255, 255, 255))
    before = content(guest.frame())
    modes = ("deep",) if away else ("s2idle", "deep")
    for index, mode in enumerate(modes):
        if away:
            guest.shell("sudo chvt 3")
            time.sleep(1)
        suspend(guest, mode, index)
        if away:
            assert guest.shell("sudo fgconsole").strip() == "3"
            guest.shell("sudo chvt 2")
        # Do not wake the renderer with keyboard input before checking pixels.
        wait_for("restored pixels", lambda: content(guest.frame(f"restored-{index}")) == before, 8)
        if away:
            wait_for("seat enabled", lambda: "libseat: session enabled" in guest.shell("tail -50 bcon.log"), 8)
        guest.key("ab"[index])
        wait_for("exact input", lambda: guest.shell("cat keys 2>/dev/null || true") == "ab"[:index+1], 8)
        print(f"PASS {mode} on VT{3 if away else 2}, restored pixels and input", flush=True)


if __name__ == "__main__":
    subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="console-sleep-", dir=CACHE))
    print(folder, flush=True)
    # A second S3 in one QEMU boot may immediately wake without a QMP
    # suspended state. Require a full S3 interval on each VT in fresh VMs.
    for away in (False, True):
        path = folder / ("away" if away else "active")
        path.mkdir()
        with machine(path, bochs=True, display=(1280, 800)) as vm:
            check(vm, away)
