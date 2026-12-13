"""Check signed RPM updates and real VT rendering on Fedora and openSUSE."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import tempfile

from package_guest import check_console, cloud_seed
from run import CACHE, HERE, ROOT, machine, wait_for

RPM = ROOT / "work/rpm"
SCRIPTS = HERE.parent / "rpm"
IMAGES = {
    "fedora": ("https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/"
               "Fedora-Cloud-Base-Generic-45-1.4.x86_64.qcow2",
               "50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0"),
    "leap": ("https://download.opensuse.org/distribution/leap/16.0/appliances/"
             "Leap-16.0-Minimal-VM.x86_64-Cloud.qcow2", None),
    "tumbleweed": ("https://download.opensuse.org/tumbleweed/appliances/"
                   "openSUSE-Tumbleweed-Minimal-VM.x86_64-Cloud.qcow2", None),
}


def packages(guest, prepare=False):
    guest.shell("cat > packages.sh", (SCRIPTS / "packages.sh").read_bytes())
    with (RPM / "packages.tar.gz").open("rb") as archive:
        subprocess.run(guest.ssh + ["sudo bash packages.sh" + (" prepare" if prepare else "")],
                       stdin=archive, check=True, timeout=2400)


def prepare(distro, path, cache):
    url, digest = IMAGES[distro]
    image = RPM / Path(url).name
    with tempfile.TemporaryDirectory(dir=path) as directory:
        tmp = Path(directory)
        if not image.exists():
            curl = ["curl", "-fsSL", "--retry", "3"]
            if not digest:
                digest = subprocess.check_output(curl + [url + ".sha256"], text=True).split()[0]
            subprocess.run(curl + [url, "-o", tmp / "image"], check=True)
            with (tmp / "image").open("rb") as source:
                if hashlib.file_digest(source, "sha256").hexdigest() != digest:
                    raise ValueError("Cloud image checksum mismatch")
            (tmp / "image").rename(image)
        cloud_seed(tmp)
        with machine(path, base=image, provision=tmp / "disk", seed=tmp / "seed.iso") as guest:
            provision = (SCRIPTS / "provision.sh").read_bytes()
            guest.shell("sudo bash -s bootstrap", provision, timeout=2400)
            packages(guest, prepare=True)
            guest.shell("bash -s minimal", (HERE / "start.sh").read_bytes())
            try:
                wait_for("minimal shell", lambda: guest.shell("test ! -f minimal-ready || echo ready").strip())
                # The PTY child can start before the first scanout and input setup.
                guest.expect("minimal", lambda frame: sum(
                    count for count, (r, g, b) in frame.crop((0, 0, 400, 64)).getcolors(400 * 64)
                    if g > 120 and r < 50 and b < 50
                ) > 150)
                guest.keys("o k ret")
                wait_for("minimal input", lambda: guest.shell("cat minimal-result 2>/dev/null || true").strip() == "ok")
            except TimeoutError:
                print(guest.shell("cat bcon.log 2>/dev/null || sudo journalctl -b -u getty@tty2 --no-pager"))
                raise
            guest.shell("""set -e
sudo systemctl stop getty@tty2
sudo rm /run/systemd/system/getty@tty2.service.d/test.conf
sudo systemctl daemon-reload
rm .bcon-smoke minimal-ready minimal-result
sudo rpm -e bcon
sudo rm -f /etc/yum.repos.d/bcon.repo /etc/zypp/repos.d/bcon.repo
sudo rm -r /var/tmp/bcon-test""")
            print("PASS minimal console before optional packages", flush=True)
            guest.shell("sudo bash -s", provision, timeout=2400)
            guest.shell("sudo systemd-run --on-active=2s systemctl poweroff")
            guest.vm.wait(timeout=120)
        (tmp / "disk").rename(cache)


def check(distro):
    path = RPM / distro
    path.mkdir(exist_ok=True)
    cache = path / "cache"
    if not cache.exists():
        prepare(distro, path, cache)
    with machine(path, base=cache) as guest:
        guest.shell('test "$(sudo cat /sys/fs/selinux/enforce)" = 1')
        packages(guest)
        guest.shell("sudo install -Dm644 /dev/stdin /usr/local/share/fonts/DejaVuSansMNerdFontMono-Regular.ttf",
                    (CACHE / "mono.ttf").read_bytes())
        check_console(guest, distro)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("distro", choices=IMAGES)
    check(parser.parse_args().distro)
