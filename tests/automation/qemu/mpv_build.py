"""Build the optional mpv Kitty producer fix inside a disposable Debian VM."""
import hashlib
from pathlib import Path
import tempfile

from extend import fetch
from gui import GUI
from run import CACHE, ROOT, machine

URL = "https://deb.debian.org/debian/pool/main/m/mpv/mpv_0.40.0.orig.tar.gz"
DIGEST = "10a0f4654f62140a6dd4d380dcf0bbdbdcf6e697556863dc499c296182f081a3"


def build():
    patch = (ROOT / "scripts/mpv-kitty-shm.patch").read_bytes()
    key = hashlib.sha256(DIGEST.encode() + patch + Path(__file__).read_bytes()).hexdigest()[:16]
    player = CACHE / f"mpv-kitty-{key}"
    if player.is_file():
        return player
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        tmp = Path(directory)
        archive = tmp / "mpv.tar.gz"
        fetch(URL, archive)
        data = archive.read_bytes()
        if hashlib.sha256(data).hexdigest() != DIGEST:
            raise RuntimeError("mpv source checksum mismatch")
        with machine(tmp, provision=tmp / "build.qcow2", base=GUI) as g:
            g.shell("""set -eu
sudo apt-get update
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    gcc libc6-dev meson ninja-build pkg-config patch libass-dev libavcodec-dev \
    libavfilter-dev libavformat-dev libavutil-dev libplacebo-dev libswresample-dev \
    libswscale-dev liblua5.2-dev libzimg-dev""", timeout=1200)
            g.shell("tar xzf -", data)
            g.shell("cd mpv-0.40.0 && patch -p1 --fuzz=0", patch)
            g.shell("cd mpv-0.40.0 && meson setup build --buildtype=release "
                    "-Dlibmpv=false -Dlua=enabled -Dzimg=enabled && ninja -j4 -C build mpv", timeout=900)
            (tmp / "mpv").write_bytes(g.shell("cat mpv-0.40.0/build/mpv", binary=True))
            g.shell("sudo systemctl poweroff --no-block")
            g.vm.wait(timeout=90)
        (tmp / "mpv").chmod(0o755)
        (tmp / "mpv").replace(player)
    return player
