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


def image_probe(guest):
    # Both fixtures are valid RGB pixels. The shared object is world-readable
    # but owned by root, and the private file must be inaccessible to tester.
    guest.shell("cat >probe.py", (HERE.parent / "kitty-shm-login.py").read_bytes())
    guest.shell("""set -e
printf RGB | sudo install -m644 /dev/stdin /dev/shm/foreign
printf RGB | sudo install -m600 /dev/stdin /tmp/private
echo 'python3 probe.py /dev/shm/foreign /tmp/private && touch probe.ok' >probe""")
    guest.keys("b a s h spc p r o b e ret")
    wait_for("Kitty login probe", lambda: guest.shell("test ! -O probe.ok || echo ok").strip(), 15)
    guest.shell("""test "$(cat /dev/shm/foreign)" = RGB && test "$(sudo cat /tmp/private)" = RGB &&
sudo rm /dev/shm/foreign /tmp/private""")
    guest.keys("ctrl+shift+s")
    wait_for("screenshot saved by the login user", lambda: guest.shell(
        'for f in ~/bcon_screenshot_*.png; do test -O "$f" && test -s "$f" && echo ok; done; true'
    ).strip(), 10)
    # Keep the service image separate from the subsequent desktop capture.
    guest.shell("mv ~/bcon_screenshot_*.png service-screenshot.png")
    screenshot = guest.shell("cat service-screenshot.png", binary=True)
    assert screenshot.startswith(b"\x89PNG\r\n\x1a\n")
    (guest.artifacts / "service-screenshot.png").write_bytes(screenshot)
    print("PASS Kitty PNG probe, file access, ownership, cleanup and screenshot", flush=True)


def service_login(guest, password, arch, *, check_media):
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
                               'pgrep -P "$pid" -x "(bcon-prompt|login)" || true').strip()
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
        if not arch:
            # Query from the authenticated PTY. The SSH control session
            # and another login on the same guest are not evidence of a seat.
            guest.keys("l o g i n c t l spc s h o w minus s e s s i o n spc s e l f "
                       f"spc shift+dot spc s e a t {run} ret")
            wait_for("primary login on seat0 VT2", lambda: guest.shell(
                f"test -O seat{run} && grep -qx Seat=seat0 seat{run} && "
                f"grep -qx VTNr=2 seat{run} && grep -qx Active=yes seat{run} && "
                f"grep -q '^TTY=pts/' seat{run} && echo ok || true").strip())
        guest.frame(f"service-shell-{run}")
        if run == 1 and check_media:
            image_probe(guest)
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


def authenticate_getty(guest, password):
    # In the Debian guest, agetty can flush queued input well after systemd
    # reports it active. Wait for the prompt on the actual text console.
    wait_for("tty2 login prompt", lambda: guest.shell(
        "sudo grep -aFq 'login: ' /dev/vcs2 && echo ready || true").strip() == "ready", 15)
    authenticate(guest, password)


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
        # The pinned Arch 1.7.1 package predates the new transfer defaults.
        service_login(guest, password, arch, check_media=not arch or session_wrapper)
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


def check_console(guest, distro, *, session_wrapper=False):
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
        if guest.case(case) is not False:
            print("PASS", distro, case, flush=True)
