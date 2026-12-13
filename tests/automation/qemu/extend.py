"""Create the application image from the basic Debian guest, once."""
from pathlib import Path
import os
import subprocess
import tempfile

from run import CACHE, HERE, machine


def fetch(url, path):
    subprocess.run(["curl", "-fLsS", "--retry", "3", url, "-o", path], check=True)


def prepare():
    target = CACHE / "apps.qcow2"
    if target.exists():
        return
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        staging = Path(directory)
        for repo, release, asset, name in [
            ("neovim/neovim", "v0.13.0", "nvim-linux-x86_64.tar.gz", "nvim.tar.gz"),
            ("sxyazi/yazi", "v26.9.1", "yazi-x86_64-unknown-linux-musl.zip", "yazi.zip"),
            ("zellij-org/zellij", "v0.46.1", "zellij-no-web-x86_64-unknown-linux-musl.tar.gz", "zellij.tar.gz"),
            ("tree-sitter/tree-sitter", "v0.27.2", "tree-sitter-linux-x64.gz", "tree.gz"),
        ]:
            fetch(f"https://github.com/{repo}/releases/download/{release}/{asset}", staging / name)
        subprocess.run(["npm", "install", "--prefix", staging / "casty", "--ignore-scripts",
                        "@sanohiro/casty@1.5.0"], check=True)
        disk = staging / "apps.qcow2"
        with machine(CACHE, provision=disk) as guest:
            guest.shell("sudo apt-get update && bash -s", (HERE / "packages.sh").read_bytes(),
                        timeout=2400)
            files = ["nvim.tar.gz", "yazi.zip", "tree.gz", "zellij.tar.gz", "casty"]
            with subprocess.Popen(["tar", "cf", "-", *files], cwd=staging, stdout=subprocess.PIPE) as tar:
                subprocess.run(guest.ssh + ["tar xf -"], stdin=tar.stdout, check=True)
                if tar.wait():
                    raise RuntimeError("Unable to send application archives")
            guest.shell("cat >ime-profile.sh", (HERE / "ime-profile.sh").read_bytes())
            guest.shell("bash -s", (HERE / "apps.sh").read_bytes(), timeout=3600)
            guest.shell("sudo systemctl poweroff --no-block")
            guest.vm.wait(timeout=120)
        os.replace(disk, target)


if __name__ == "__main__":
    prepare()
