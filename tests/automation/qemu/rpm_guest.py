"""Check signed RPM updates and real VT rendering on Fedora and openSUSE."""
import argparse
import hashlib
from pathlib import Path
import secrets
import subprocess
import time
import tempfile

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
        (tmp / "meta-data").write_text("instance-id: bcon-test\n")
        (tmp / "user-data").write_text(f"""#cloud-config
users:
  - name: tester
    shell: /bin/bash
    sudo: ALL=(ALL) NOPASSWD:ALL
    ssh_authorized_keys:
      - {(CACHE / 'key.pub').read_text().strip()}
""")
        subprocess.run(["genisoimage", "-quiet", "-output", "seed.iso", "-volid", "cidata",
                        "-joliet", "-rock", "user-data", "meta-data"], cwd=tmp, check=True)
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


def service_login(guest, password):
    # Exercise the packaged service without a login profile or an autologin.
    guest.shell("""set -e
sudo bcon --init-config=system
sudo systemctl disable getty@tty2
sudo systemctl enable --now bcon@tty2
sudo chvt 2""")

    def prompt():
        # Cloud images can have another login on their serial console.
        return guest.shell("""pid=$(systemctl show -p MainPID --value bcon@tty2)
ps --ppid "$pid" -o pid=,comm=,label= | grep ' login .*:local_login_t:' || true""").strip()

    for run in (1, 2, 3):
        if run == 2:
            guest.shell("""set -e
sudo systemctl stop bcon@tty2
sudo bcon --init-config=system,jp --force
sudo systemctl start bcon@tty2""")
        wait_for("system login prompt", prompt)
        old = prompt()
        time.sleep(1)
        guest.frame(f"service-login-{run}")
        authenticate(guest, password)
        # An open PAM session alone is insufficient. Check a command executed
        # through the PTY and verify the file owner and real user ID over SSH.
        wait_for("authenticated shell", lambda: guest.shell(
            "ps -u tester -o tty=,comm= | grep -E '^pts/[0-9]+ +bash$' || true").strip())
        guest.keys(f"i d spc minus u spc shift+dot spc u i d {run} ret")
        wait_for("service UID", lambda: guest.shell(
            f'test -O uid{run} && test "$(cat uid{run})" = "$(id -u)" && echo ok || true').strip())
        guest.frame(f"service-shell-{run}")
        if run == 2:
            convert(guest, "service")
        guest.keys("e x i t ret")
        wait_for("new login prompt", lambda: bool(current := prompt()) and current != old)
        wait_for("private IME shutdown", lambda: not guest.shell("pgrep -u tester -x fcitx5 || true").strip())
        if run == 1:
            print("PASS bcon@tty2 default system login and logout", flush=True)
    guest.shell("""set -e
test "$(sudo cat /sys/fs/selinux/enforce)" = 1
sudo find /var/cache/bcon -type f -print -quit | grep -q .
sudo systemctl disable --now bcon@tty2
sudo rm /etc/bcon/config.toml""")
    print("PASS bcon@tty2 authentication, shell, IME, logout and relogin", flush=True)


def authenticate(guest, password):
    guest.keys("t e s t e r ret")
    time.sleep(1)
    guest.keys(" ".join(password) + " ret")


def convert(guest, prefix):
    wait_for("login and IME", lambda: guest.shell("pgrep -u tester -x fcitx5 || true").strip())
    time.sleep(1)
    guest.keys("e c h o spc ctrl+spc n i h o n g o")
    time.sleep(.4)
    guest.frame(prefix + "-inline")
    guest.keys("spc spc")
    time.sleep(.5)
    guest.frame(prefix + "-candidates")
    guest.keys("up ret ctrl+spc spc shift+dot spc r e s u l t ret")
    wait_for("Japanese commit", lambda: guest.shell("cat result 2>/dev/null || true").strip() == "日本語")
    guest.shell("mv result " + prefix + "-result")


def login(guest):
    # Exercise the distribution's own PAM stack. The account and password
    # exist only inside this offline overlay.
    password = secrets.token_hex(10)
    guest.shell("sudo /usr/sbin/chpasswd", f"tester:{password}\n".encode())
    try:
        service_login(guest, password)
    finally:
        log = guest.shell("sudo journalctl -b -u bcon@tty2 --no-pager")
        (guest.artifacts / "service.log").write_text(log)
    guest.shell("""cat >> .bash_profile <<'PROFILE'
if [ "$(tty)" = /dev/tty2 ] && command -v bcon >/dev/null 2>&1; then
    exec bcon
fi
PROFILE
sudo chvt 2 && sudo systemctl restart getty@tty2""")
    time.sleep(2)
    authenticate(guest, password)
    convert(guest, "getty")
    guest.keys("e x i t ret")
    wait_for("bcon logout", lambda: not guest.shell("pgrep -u tester -x bcon || true").strip())
    guest.shell("sudo systemctl stop getty@tty2")
    print("PASS login and candidate selection", flush=True)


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
        print(guest.shell("""set -e
sudo fc-cache -f
bcon --init-config=user,jp
grep '^symbols = .*Nerd' .config/bcon/config.toml
grep '^cjk = ' .config/bcon/config.toml
grep '^emoji = ' .config/bcon/config.toml
mkdir -p .config/fcitx5"""))
        engine = "anthy" if distro == "leap" else "mozc"
        guest.shell("bash -s " + engine, (HERE / "ime-profile.sh").read_bytes())
        login(guest)
        guest.upload(installed=True)
        if distro == "fedora":
            guest.shell("grep -q Noto-COLRv1.ttf bcon.log")

        for case in ("input", "kitty", "eza", "ime-edge", "unicode",
                     "chafa" if distro == "tumbleweed" else "sixel"):
            guest.case(case)
            print("PASS", distro, case, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("distro", choices=IMAGES)
    check(parser.parse_args().distro)
