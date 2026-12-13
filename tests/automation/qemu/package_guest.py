"""Shared real-console checks for installed distribution packages."""
import secrets
import subprocess
import time

from run import CACHE, HERE, wait_for


def cloud_seed(tmp, *, boot_commands=""):
    (tmp / "meta-data").write_text("instance-id: bcon-test\n")
    (tmp / "user-data").write_text(f"""#cloud-config
{boot_commands}users:
  - name: tester
    shell: /bin/bash
    sudo: ALL=(ALL) NOPASSWD:ALL
    ssh_authorized_keys:
      - {(CACHE / 'key.pub').read_text().strip()}
""")
    subprocess.run(["genisoimage", "-quiet", "-output", "seed.iso", "-volid", "cidata",
                    "-joliet", "-rock", "user-data", "meta-data"], cwd=tmp, check=True)


def service_login(guest, password, arch):
    # Exercise the packaged service without a login profile or an autologin.
    if arch:
        guest.shell("pacman -Qo /etc/bcon/config.toml && test -s /etc/bcon/config.toml")
    else:
        guest.shell("sudo bcon --init-config=system")
    guest.shell("""set -e
sudo systemctl disable getty@tty2
sudo systemctl enable --now bcon@tty2
sudo chvt 2""")

    def prompt():
        # Cloud images can have another login on their serial console.
        if arch:
            return guest.shell('pid=$(systemctl show -p MainPID --value bcon@tty2); '
                               'pgrep -P "$pid" -x login || true').strip()
        return guest.shell("""pid=$(systemctl show -p MainPID --value bcon@tty2)
ps --ppid "$pid" -o pid=,comm=,label= | grep ' login .*:local_login_t:' || true""").strip()

    for run in (1, 2, 3):
        if run == 2:
            guest.shell("sudo systemctl stop bcon@tty2")
            if arch:
                # The AUR package ships its own default configuration.
                guest.shell("sudo tee -a /etc/bcon/config.toml >/dev/null",
                            b"\n[terminal]\nime = true\n")
            else:
                guest.shell("sudo bcon --init-config=system,jp --force")
            guest.shell("sudo systemctl start bcon@tty2")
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
    if not arch:
        guest.shell("""set -e
test "$(sudo cat /sys/fs/selinux/enforce)" = 1
sudo find /var/cache/bcon -type f -print -quit | grep -q .""")
    guest.shell("""set -e
sudo systemctl disable --now bcon@tty2
sudo rm /etc/bcon/config.toml""")
    print("PASS bcon@tty2 authentication, shell, IME, logout and relogin", flush=True)


def authenticate(guest, password):
    guest.keys("t e s t e r ret")
    time.sleep(1)
    guest.keys(" ".join(password) + " ret")


def convert(guest, prefix):
    wait_for("login and IME", lambda: guest.shell("pgrep -u tester -x fcitx5 || true").strip())
    # Fcitx can be running while bcon is still retrying the D-Bus connection.
    if prefix == "service":
        journal = "sudo journalctl -b -u bcon@tty2 --no-pager"
    else:
        journal = "sudo journalctl -b -t bcon-session --no-pager"
    wait_for("bcon IME connection", lambda: guest.shell(
        f"{journal} | grep -F 'fcitx5 IME thread started' || true").strip())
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


def login(guest, arch, session_wrapper):
    # Exercise the distribution's own PAM stack. The account and password
    # exist only inside this offline overlay.
    password = secrets.token_hex(10)
    guest.shell("sudo /usr/sbin/chpasswd", f"tester:{password}\n".encode())
    try:
        service_login(guest, password, arch)
    finally:
        log = guest.shell("sudo journalctl -b -u bcon@tty2 --no-pager")
        (guest.artifacts / "service.log").write_text(log)
    executable = "/usr/bin/bcon-session" if session_wrapper else "bcon"
    guest.shell(f"""cat >> .bash_profile <<'PROFILE'
if [ "$(tty)" = /dev/tty2 ] && command -v bcon >/dev/null 2>&1; then
    export RUST_LOG=info
    exec {executable} 2> >(systemd-cat -t bcon-session)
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


def check_console(guest, distro, *, session_wrapper=False, legacy_kitty=False):
    print(guest.shell("""set -e
sudo fc-cache -f
bcon --init-config=user,jp
grep '^symbols = .*Nerd' .config/bcon/config.toml
grep '^cjk = ' .config/bcon/config.toml
grep '^emoji = ' .config/bcon/config.toml
mkdir -p .config/fcitx5"""))
    engine = "anthy" if distro == "leap" else "mozc"
    guest.shell("bash -s " + engine, (HERE / "ime-profile.sh").read_bytes())
    login(guest, distro == "arch", session_wrapper)
    guest.upload(installed=True)
    if distro == "fedora":
        guest.shell("grep -q Noto-COLRv1.ttf bcon.log")

    for case in ("input", "kitty", "eza", "ime-edge", "unicode",
                 "chafa" if distro in ("arch", "tumbleweed") else "sixel"):
        if case == "kitty" and legacy_kitty:
            # AUR 1.7.1 fills 4x2 cells. Check its seam and deletion, but
            # never accept this geometry for a build of the current tree.
            guest.case(case, kitty_size=(40, 40))
            print("KNOWN ISSUE AUR 1.7.1-1 scales 32x24 Kitty pixels to 40x40", flush=True)
            continue
        guest.case(case)
        print("PASS", distro, case, flush=True)
