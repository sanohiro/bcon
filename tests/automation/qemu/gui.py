"""One-time, separate Wayland layer. The regular test image stays read-only."""

import hashlib
import subprocess
import tempfile
from pathlib import Path

from extend import fetch
from run import CACHE, machine

GUI = CACHE / "gui.qcow2"
ASSETS = [
    (
        "ghostty.deb",
        (
            "mkasberg/ghostty-ubuntu/releases/download/1.4.0-0-ppa2/"
            "ghostty_1.4.0-0.ppa2_amd64_trixie.deb"
        ),
        "82cae2f554a6a666ac9a79095f32d1e9f100a000aa4ba5d45cfea22e1e16c2b6",
    ),
    (
        "wezterm",
        (
            "wezterm/wezterm/releases/download/20240203-110809-5046fc22/"
            "WezTerm-20240203-110809-5046fc22-Ubuntu20.04.AppImage"
        ),
        "34010a07076d2272c4d4f94b5e0dae608a679599e8d729446323f88f956c60f0",
    ),
]


def prepare():
    if GUI.exists():
        return
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        tmp = Path(directory)
        for name, path, digest in ASSETS:
            fetch("https://github.com/" + path, tmp / name)
            if hashlib.sha256((tmp / name).read_bytes()).hexdigest() != digest:
                raise RuntimeError("Checksum mismatch for " + name)
        layer = tmp / GUI.name
        with machine(CACHE, provision=layer, base=CACHE / "apps.qcow2") as g:
            archive = subprocess.check_output(["tar", "cf", "-", "ghostty.deb", "wezterm"], cwd=tmp)
            g.shell(
                """set -eu
tar xf -
sudo apt-get update
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    weston kitty ./ghostty.deb libxcb-keysyms1 libxcb-image0 libxcb-icccm4 libxcb-xkb1 \
    libxcb-ewmh2 libxkbcommon-x11-0 libxcb-cursor0 libxcb-util1 libgl1 dbus-x11 fcitx5-frontend-gtk4
chmod +x wezterm
./wezterm --appimage-extract >/dev/null
./squashfs-root/AppRun --version
kitty --version
ghostty +version
sudo apt-get clean
sudo systemctl poweroff --no-block""",
                archive,
                timeout=1800,
            )
            g.vm.wait(timeout=120)
        layer.replace(GUI)


# A separate backing layer upgrades existing guest caches without modifying
# the shared image or downloading the other terminal packages again.
EXTRA_GUI = CACHE / "gui-foot-alacritty.qcow2"
EXTRA_TERMS = ("foot", "alacritty")


def prepare_extra():
    if EXTRA_GUI.exists():
        return
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        tmp = Path(directory)
        layer = tmp / EXTRA_GUI.name
        with machine(tmp, provision=layer, base=GUI) as g:
            g.shell("""set -eu
sudo apt-get update
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends foot alacritty
foot --version
alacritty --version
sudo apt-get clean
sudo systemctl poweroff --no-block""", timeout=900)
            g.vm.wait(timeout=120)
        layer.replace(EXTRA_GUI)


RIO_GUI = CACHE / "gui-rio-0.5.32.qcow2"


def prepare_rio():
    """Rio's Linux backend needs a Vulkan ICD even on software guests."""
    if RIO_GUI.exists():
        return
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        tmp = Path(directory)
        package = tmp / "rio.deb"
        fetch("https://github.com/raphamorim/rio/releases/download/v0.5.32/"
              "rioterm_0.5.32_amd64_wayland.deb", package)
        if hashlib.sha256(package.read_bytes()).hexdigest() != (
            "99c503908ec4a5ecfd495ef4dcd0a982da8ffd2503beaf2f236a7faf7fe05d52"
        ):
            raise RuntimeError("Checksum mismatch for Rio")
        layer = tmp / RIO_GUI.name
        with machine(tmp, provision=layer, base=GUI) as g:
            g.shell("""set -eu
cat >rio.deb
sudo apt-get update
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ./rio.deb mesa-vulkan-drivers libvulkan1
rio --version
rm rio.deb
sudo apt-get clean
sudo systemctl poweroff --no-block""", package.read_bytes(), timeout=900)
            g.vm.wait(timeout=120)
        layer.replace(RIO_GUI)


TABBY_GUI = CACHE / "gui-tabby-1.0.238.qcow2"
TABBY_SHA = "5ea2b9aa84f2b5cdcb98cb7e94bd3d92de48c96254a98b52bf2d1f30a52d1d1c"


def prepare_tabby():
    if TABBY_GUI.exists():
        return
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        tmp = Path(directory)
        package = tmp / "tabby-1.0.238.deb"
        fetch("https://github.com/Eugeny/tabby/releases/download/v1.0.238/"
              "tabby-1.0.238-linux-x64.deb", package)
        if hashlib.sha256(package.read_bytes()).hexdigest() != TABBY_SHA:
            raise RuntimeError("Checksum mismatch for Tabby")
        layer = tmp / TABBY_GUI.name
        with machine(tmp, provision=layer, base=GUI) as g:
            g.shell("""set -eu
cat >tabby.deb
sudo apt-get update
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    libatk-bridge2.0-0 libgtk-3-0 libasound2t64 libnss3 libnotify4 libsecret-1-0 libxtst6
dpkg-deb -x tabby.deb .
dpkg-deb -f tabby.deb Version >tabby.version
rm tabby.deb
sudo apt-get clean
sudo systemctl poweroff --no-block""", package.read_bytes(), timeout=900)
            g.vm.wait(timeout=120)
        layer.replace(TABBY_GUI)
