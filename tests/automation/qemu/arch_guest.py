"""Exercise the external bcon AUR package inside a disposable Arch guest."""
import hashlib
import subprocess
import tempfile
import time
from pathlib import Path

from package_guest import check_console, cloud_seed
from run import HERE, ROOT, Guest, image_bars, machine
from screen import cell

ARCH = ROOT / "work/arch"
IMAGE = "Arch-Linux-x86_64-cloudimg.qcow2"
# A PKGBUILD is executable code. Review and pin new revisions before building.
REV = "7da151e30f7821060b68509d4635aaa34e30a8fa"
AUR = "https://aur.archlinux.org/cgit/aur.git/plain/"
RECIPE = "8b3e145a1a1b6cea2e83188ffbaeaf254830726c42c52166fe65b72d0495586c"


def fetch(url, path, digest):
    subprocess.run(["curl", "-fsSL", "--retry", "3", url, "-o", path], check=True)
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != digest:
            raise ValueError(f"Checksum mismatch for {path.name}")


def prepare(cache):
    image = ARCH / IMAGE
    with tempfile.TemporaryDirectory(dir=ARCH) as directory:
        tmp = Path(directory)
        if not image.exists():
            url = "https://geo.mirror.pkgbuild.com/images/latest/" + IMAGE
            digest = subprocess.check_output(["curl", "-fsSL", url + ".SHA256"], text=True).split()[0]
            fetch(url, tmp / IMAGE, digest)
            (tmp / IMAGE).rename(image)
        # QEMU provides the host RTC. Waiting for NTP blocks SSH on the
        # restricted network used for subsequent offline boots.
        cloud_seed(tmp, boot_commands="""bootcmd:
  - [systemctl, mask, --now, systemd-time-wait-sync.service]
  - [systemctl, enable, --now, --no-block, sshd.service]
""")
        fetch(AUR + "PKGBUILD?h=bcon&id=" + REV, tmp / "PKGBUILD", RECIPE)
        fetch(AUR + "bcon-default.toml?h=bcon&id=" + REV, tmp / "bcon-default.toml",
              "af5168650c5ce8736308a6f5320519ddff676213aaa3c14f323eb14ceb14f538")
        with machine(ARCH, base=image, provision=tmp / "disk", seed=tmp / "seed.iso") as guest:
            guest.shell("mkdir aur")
            for name in ("PKGBUILD", "bcon-default.toml"):
                guest.shell("cat > aur/" + name, (tmp / name).read_bytes())
            subprocess.run(guest.ssh + ["bash -s"], check=True, timeout=3600,
                           input=(HERE.parent / "arch/provision.sh").read_bytes())
            guest.shell("sudo systemd-run --on-active=2s systemctl poweroff")
            guest.vm.wait(timeout=120)
        (tmp / "disk").rename(cache)


class Aur171Guest(Guest):
    """Record only reproduced 1.7.1 defects. All other failures stay fatal."""

    def case(self, name):
        self.regressions = []
        super().case(name)
        if self.regressions:
            print(f"XFAIL AUR 1.7.1-1 {name}: " + ", ".join(self.regressions), flush=True)
            return False
        return True

    def known_frame(self, label, frame):
        if label == "kitty" and image_bars(frame, "kitty", kitty_size=(40, 40)):
            return "32x24 image stretched to 40x40"
        if label in ("edge-preedit", "edge-conversion"):
            # Only the first wide character fits at column 99.
            gray = frame.convert("L")
            ref = self.font.kana if label == "edge-preedit" else self.font.japanese
            # Use the same reverse-video tolerance as Font.find.
            first = [cell(gray, x, 0) for x in (98, 99)]
            distance = sum((a ^ b).bit_count() for a, b in zip(first, ref))
            if (all(first) and not gray.crop((908, 8, 988, 28)).getbbox() and
                    distance <= .52 * sum(x.bit_count() for x in ref[:2])):
                return label + " clipped"
        if label == "chafa" and frame.getbbox() == (8, 148, 18, 168):
            if self.shell("grep -F 'Sixel image decode complete: 200x102' bcon.log || true"):
                return "decoded Sixel missing from display"

    def expect(self, label, condition):
        start = time.monotonic()

        def check(frame):
            if condition(frame):
                return True
            if time.monotonic() - start >= 2 and (issue := self.known_frame(label, frame)):
                self.regressions.append(issue)
                return True
            return False

        super().expect(label, check)


def check_package(guest):
    print(guest.shell("""set -e
pacman -Q bcon mesa fontconfig
test "$(pacman -Q bcon)" = "bcon 1.7.1-1"
pacman -Qk bcon
command -v fc-cache
grep -Fx 'ExecStart=/usr/bin/bcon' /usr/lib/systemd/system/bcon@.service
grep -Fx 'Exec=/usr/bin/bcon-session' /usr/share/xsessions/bcon.desktop
grep -Fx 'TryExec=/usr/bin/bcon' /usr/share/xsessions/bcon.desktop"""))
    # This exact recipe rewrites the desktop entry but misses the wrapper.
    # Keep the discrepancy visible without patching the installed package.
    if guest.shell("grep -Fx 'exec /usr/local/bin/bcon' /usr/bin/bcon-session || true"):
        print("KNOWN ISSUE bcon 1.7.1-1 AUR desktop wrapper points to /usr/local/bin/bcon", flush=True)


def install_checkout(guest):
    # Apply the recipe's /usr prefix only in a second, disposable overlay.
    for name, dest in (("target/release/bcon", "/usr/bin/bcon"),
                       ("bcon-session", "/usr/bin/bcon-session"),
                       ("bcon-recovery@.service", "/usr/lib/systemd/system/bcon-recovery@.service"),
                       ("bcon@.service", "/usr/lib/systemd/system/bcon@.service"),
                       ("bcon.desktop", "/usr/share/xsessions/bcon.desktop")):
        data = (ROOT / name).read_bytes()
        if name in ("bcon@.service", "bcon.desktop"):
            data = data.replace(b"/usr/local/bin/", b"/usr/bin/")
        mode = "755" if dest.startswith("/usr/bin/") else "644"
        guest.shell(f"sudo install -m{mode} /dev/stdin {dest}", data)
    guest.shell("sudo systemctl daemon-reload")


def check():
    ARCH.mkdir(exist_ok=True)
    cache = ARCH / ("cache-" + REV)
    if not cache.exists():
        prepare(cache)
    failures = []
    for variant in ("aur", "checkout"):
        artifacts = ARCH / variant
        artifacts.mkdir(exist_ok=True)
        print(f"Arch Linux ({variant})", flush=True)
        try:
            cls = Aur171Guest if variant == "aur" else Guest
            with machine(artifacts, base=cache, guest_cls=cls) as guest:
                if variant == "aur":
                    check_package(guest)
                else:
                    install_checkout(guest)
                check_console(guest, "arch", session_wrapper=variant == "checkout")
        except Exception as exc:
            exc.add_note(f"Arch {variant} artifacts: {artifacts}")
            failures.append(exc)
    if failures:
        raise ExceptionGroup("Arch console checks failed", failures)


if __name__ == "__main__":
    check()
