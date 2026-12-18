"""Exercise kernel console modes, fallback drivers and interrupted monitor changes."""
import argparse
import os
import subprocess
import tempfile
import time
from pathlib import Path

from PIL import Image

from display import chord, connectors, dimensions, send_keys, terminal
from run import CACHE, ROOT, machine, wait_for


def check_frame(case, label, expected):
    with Image.open(case / f"{label}.png") as frame:
        if frame.size != expected:
            raise AssertionError(f"{case.name}/{label} expected {expected}, got {frame.size}")


def boot_cases(folder, *, issue58=False):
    # Directly boot the guest's own matching kernel and initrd with video=.
    # Neither the cached disk nor the host boot configuration is changed.
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        source = folder / "bochs"
        source.mkdir()
        with machine(source, display=(1280, 800), bochs=True, require_kvm=issue58) as guest:
            cmdline = guest.shell("cat /proc/cmdline").strip()
            kernel, initrd = (Path(tmp) / name for name in ("vmlinuz", "initrd.img"))
            for path in kernel, initrd:
                path.write_bytes(guest.shell(f"sudo cat /boot/{path.name}-$(uname -r)", binary=True))
            if not issue58:
                guest.upload()
                guest.case("vt")
                guest.case("geometry")
                guest.case("mouse")
                print("PASS Bochs VGA, VT and software pointer", flush=True)

        # Issue #58. A successful initial modeset can still be followed by
        # ENOMEM on the first flip. Check actual content and subsequent flips.
        for initial, choice, expected, bochs in [
                ("1920x1080", "auto", (1920, 1080), True),
                ("1920x1080", "1920x1080", (1920, 1080), True),
                ("1920x1080", "auto", (1920, 1080), False),
                ("1024x768", "auto", (1280, 800), False),
                ("1920x1080", "preferred", (1280, 800), False),
                ("1024x768", "current", (1024, 768), False),
                ("1920x1080", "123x456", (1920, 1080), False),
                ("1024x768", "1920x1080@60", (1920, 1080), False)]:
            if issue58 and not bochs:
                continue
            case = folder / (("bochs-" if bochs else "") + f"{initial}-{choice}")
            case.mkdir()
            boot = kernel, initrd, f"{cmdline} video={initial}"
            with machine(case, display=(1280, 800), bochs=bochs, kernel_boot=boot,
                         require_kvm=issue58) as guest:
                if issue58:
                    # Check the actual VGA memory BAR, not just the requested QEMU options.
                    bars = [region["size"] for bus in guest.qmp("query-pci")
                            for device in bus["devices"] if device["class_info"]["class"] == 0x0300
                            for region in device["regions"] if region["bar"] == 0]
                    if bars != [16 * 1024 * 1024]:
                        raise RuntimeError(f"Expected 16 MiB VGA, got BAR sizes {bars}")
                    guest.shell("grep -q bochs /sys/class/graphics/fb0/name && "
                                "grep -qx 1920,1080 /sys/class/graphics/fb0/virtual_size")
                    print("KVM enabled, Bochs 16 MiB, fbcon 1920x1080", flush=True)
                before = guest.frame("console").size
                assert before == tuple(map(int, initial.split("x"))), before
                guest.shell(f"printf '\\n[display]\\nresolution = \"{choice}\"\\n' >>.config/bcon/config.toml")
                guest.upload(release=issue58)
                check_frame(case, "boot", expected)
                if choice == "123x456":
                    guest.shell("grep -q 'unavailable display.resolution' bcon.log")
                if choice.endswith("@60"):
                    guest.shell("grep -q 'Display mode: 1920x1080 @ 60Hz' bcon.log")
                guest.case("vt")
                for attempt in range(3):
                    check_frame(case, f"vt-{attempt}", expected)
                guest.display = expected
                guest.case("input")
                check_frame(case, "input", expected)
                check_frame(case, "input-after", expected)
                print("PASS", case.name, initial, choice, expected, flush=True)


def resources(guest):
    # Count kernel framebuffers as well as bcon's open files. Keep RSS for
    # diagnosis, since allocator and shader caches can grow during warm-up.
    sample = guest.shell(f"ls /proc/{guest.pid}/fd | wc -l; "
                         "sudo grep -c '^framebuffer' /sys/kernel/debug/dri/0/framebuffer; "
                         f"awk '/^VmRSS:/ {{print $2}}' /proc/{guest.pid}/status")
    return tuple(map(int, sample.split()))


def interruptions(guest):
    cable, active, logged = connectors(guest)
    guest.rotation = 270
    guest.shell("printf '\\n[display]\\nrotation = 270\\n' >>.config/bcon/config.toml")
    guest.upload()
    pid = terminal(guest)
    grid = dimensions(guest, pid)
    active(1)
    cable(2, "on")
    chord(guest, "p", 2.5)
    active(2)
    assert logged("Waiting for display confirmation")
    cable(2, "off")
    active(1)
    guest.ready("lost-target")
    assert dimensions(guest, pid) == grid
    print("PASS unplug during preview", flush=True)

    guest.shell("sudo timeout 4 chvt 1")
    cable(2, "on")
    cable(1, "off")
    guest.shell("sudo timeout 4 chvt 2")
    active(2)
    wait_for("PTY resize after VT switch", lambda: dimensions(guest, pid) != grid, 5)
    print("PASS connector replacement on another VT", flush=True)

    samples = []
    for cycle in range(16):
        if cycle:
            cable(2, "on")
            cable(1, "off")
            active(2)
        cable(1, "detect")
        cable(2, "off")
        active(1)
        guest.ready("restored")
        assert dimensions(guest, pid) == grid
        samples.append(resources(guest))
    (guest.artifacts / "resources.tsv").write_text(
        "fd\tframebuffers\trss_kib\n" + "".join(f"{a}\t{b}\t{c}\n" for a, b, c in samples))
    for column in (0, 1):
        baseline = max(row[column] for row in samples[:4])
        assert max(row[column] for row in samples[-4:]) <= baseline + 1, samples
    guest.case("input")
    print("PASS repeated switching, FD/FB/RSS KiB", samples[0], samples[-1], flush=True)


def pane_shortcuts(guest):
    pid = terminal(guest)
    full = dimensions(guest, pid)
    guest.keys("ctrl+shift+ret")
    wait_for("split pane", lambda: dimensions(guest, pid) != full, 5)
    split = dimensions(guest, pid)
    send_keys(guest, True, "ctrl", "alt", "shift", "left")
    time.sleep(.5)
    send_keys(guest, False, "left")
    wait_for("resize pane", lambda: dimensions(guest, pid) != split, 5)
    for key in "prs":
        send_keys(guest, True, key)
        time.sleep(.12)
        send_keys(guest, False, key)
    # Keep S down past the deadline, releasing Alt halfway through.
    send_keys(guest, True, "s")
    time.sleep(1)
    send_keys(guest, False, "alt")
    time.sleep(1.4)
    send_keys(guest, False, "s", "shift", "ctrl")
    guest.health()
    assert guest.shell("grep -c 'Display shortcut' bcon.log || true").strip() == "0"
    print("PASS pane resize, short taps and interrupted hold", flush=True)


def uefi(folder):
    if "BCON_OVMF" in os.environ:
        firmware = Path(os.environ["BCON_OVMF"]).resolve()
    else:
        firmware = next((path for path in (Path("/usr/share/OVMF"), CACHE / "firmware/usr/share/OVMF")
                         if (path / "OVMF_CODE_4M.fd").is_file()), None)
        if firmware is None:
            print("SKIP UEFI (set BCON_OVMF to the OVMF firmware directory)", flush=True)
            return
    case = folder / "uefi"
    case.mkdir()
    with machine(case, display=(1280, 800), ovmf=firmware) as guest:
        guest.shell("test -d /sys/firmware/efi")
        assert guest.frame("console").size == guest.display
        guest.upload()
        guest.case("vt")
        guest.case("input")
        print("PASS UEFI boot, VT and input", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--issue58", action="store_true", help="Run only the release KVM 1080p checks")
    args = parser.parse_args()
    build = ["cargo", "build", "--locked", "--target-dir", ROOT / "target"]
    if args.issue58:
        build.append("--release")
    subprocess.run(build, cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="display-stress-", dir=CACHE))
    print(folder, flush=True)
    if args.issue58:
        boot_cases(folder, issue58=True)
        return
    dual = folder / "dual"
    dual.mkdir()
    with machine(dual, display=(800, 1280), outputs=2) as guest:
        interruptions(guest)
    no_edid = folder / "no-edid"
    no_edid.mkdir()
    with machine(no_edid, display=(1280, 800), edid=False) as guest:
        guest.shell("test -z \"$(od -An -tx1 /sys/class/drm/card0-Virtual-1/edid)\"")
        guest.upload()
        guest.case("vt")
        guest.case("geometry")
        print("PASS virtio without EDID", flush=True)
        pane_shortcuts(guest)
    uefi(folder)
    boot_cases(folder)


if __name__ == "__main__":
    main()
