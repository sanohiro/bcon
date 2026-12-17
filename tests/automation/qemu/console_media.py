"""Check the checkout's systemd console as an authenticated, non-root user."""
from pathlib import Path
import hashlib
import secrets
import subprocess
import sys
import tempfile
import time

from package_guest import authenticate, image_probe
from run import CACHE, HERE, ROOT, image_bars, machine, wait_for
from screen import bars


def check_shared_shells(guest, session):
    """Check actual process membership, independent PTYs and job control."""
    def shells():
        return guest.shell("ps -u tester -o pid=,ppid=,sid=,pgid=,tty=,comm= | "
                           "awk '$5 ~ /^pts/ && $6 == \"bash\" {print $1,$2,$3,$4,$5}'").splitlines()

    def expect(count):
        wait_for(f"{count} login shells", lambda: len(shells()) == count, 8)
        rows = [line.split() for line in shells()]
        assert len({row[4] for row in rows}) == count, rows
        assert len({row[1] for row in rows}) == 1, rows
        for pid, parent, sid, pgid, tty in rows:
            assert pid == sid == pgid, rows
            assert f"/session-{session}.scope" in guest.shell(f"cat /proc/{int(pid)}/cgroup")
        return {row[0] for row in rows}

    first = expect(1)
    guest.shell("""echo 'echo "$SHELL" > login-shell' > verify""")
    guest.keys("b a s h spc v e r i f y ret")
    wait_for("account shell restored", lambda: guest.shell(
        "test ! -s login-shell || cat login-shell").strip() == "/bin/bash", 5)
    guest.key("ctrl", "shift", "ret")
    split = expect(2) - first
    guest.key("ctrl", "shift", "t")
    expect(3)
    guest.keys("e x i t ret")
    expect(2)
    guest.key("ctrl", "shift", "left")
    guest.keys("e x i t ret")
    assert expect(1) == split
    assert guest.shell("loginctl show-seat seat0 -p ActiveSession --value").strip() == session
    print("PASS one login scope and independent PTYs after primary exit", flush=True)


def install_console(guest, shared=False, profile="debug"):
    subprocess.run(["strip", "-o", guest.tmp / "bcon", ROOT / "target" / profile / "bcon"], check=True)
    guest.shell("sudo install -Dm755 /dev/stdin /usr/local/bin/bcon", (guest.tmp / "bcon").read_bytes())
    for unit in ("bcon@.service", "bcon-recovery@.service"):
        guest.shell(f"sudo install -m644 /dev/stdin /etc/systemd/system/{unit}",
                    (ROOT / unit).read_bytes())
    password = secrets.token_hex(10)
    guest.shell("sudo chpasswd", f"tester:{password}\n".encode())
    if shared and "--shell " not in guest.shell("LC_ALL=C /bin/login --help"):
        # The Debian 13 base image predates login --shell. Exercise the
        # distro binary in this overlay only, keeping the guest PAM stack.
        name = "login_4.16.0-2+really2.42.4-1_amd64.deb"
        package = CACHE / name
        if not package.exists():
            data = subprocess.check_output(["curl", "-fsSL", "--retry", "3",
                "https://deb.debian.org/debian/pool/main/u/util-linux/" + name])
        else:
            data = package.read_bytes()
        if hashlib.sha256(data).hexdigest() != "31600f4ed24e829ae8b6471c7950ac13a502136386e48ff1a8f2fee132f31e01":
            raise ValueError("Unexpected Debian login package digest")
        if not package.exists():
            package.write_bytes(data)
        guest.shell("cat >login.deb && dpkg-deb -x login.deb newer && "
                    "sudo install -m755 newer/usr/bin/login /usr/bin/login", data)
    supported = "--shell " in guest.shell("LC_ALL=C /bin/login --help")
    assert not shared or supported, "console-session requires login --shell"
    return password, supported


def check(guest, shared=False):
    password, shared = install_console(guest, shared)
    guest.shell("""set -e
test ! -e /etc/bcon/config.toml
sudo systemctl daemon-reload
sudo systemd-analyze verify bcon@tty2.service
sudo systemctl mask --runtime --now getty@tty2
sudo chvt 2
sudo systemctl start bcon@tty2""")
    wait_for("login prompt", lambda: guest.shell(
        'pid=$(systemctl show -p MainPID --value bcon@tty2); '
        'pgrep -P "$pid" -x "(bcon-prompt|login)" || true').strip())
    pid = int(guest.shell("systemctl show -p MainPID --value bcon@tty2"))
    assert pid > 1
    time.sleep(1)
    guest.frame("login")
    authenticate(guest, password)
    wait_for("tester shell", lambda: guest.shell(
        "ps -u tester -o tty=,comm= | grep -E '^pts/[0-9]+ +bash$' || true").strip())

    def active_session():
        return guest.shell("loginctl show-seat seat0 -p ActiveSession --value").strip()

    session = active_session()
    assert session.isalnum(), session
    props = guest.shell(f"loginctl show-session {session} -p Name -p TTY -p VTNr -p Active -p Remote")
    assert {"Name=tester", "VTNr=2", "Active=yes", "Remote=no"} <= set(props.splitlines()), props
    assert any(line.startswith("TTY=pts/") for line in props.splitlines()), props
    if shared:
        check_shared_shells(guest, session)

    def caps():
        return guest.shell("cat /sys/class/leds/*::capslock/brightness").split()

    guest.key("caps_lock")
    wait_for("Caps Lock on", lambda: caps() == ["1"], 5)
    guest.shell("sudo chvt 3")
    wait_for("inactive console", lambda: guest.shell(
        f"loginctl show-session {session} -p Active --value").strip() == "no", 10)
    guest.shell("sudo systemctl kill --kill-whom=main --signal=USR1 bcon@tty2")
    wait_for("stale acquire ignored", lambda: guest.shell(
        "sudo journalctl -b -u bcon@tty2 | grep 'Ignoring VT acquire' || true").strip(), 5)
    assert guest.shell("sudo fgconsole").strip() == "3"
    guest.shell("sudo chvt 2")
    wait_for("reactivated console", lambda: active_session() == session, 10)
    # logind updates ActiveSession before bcon finishes resuming libinput.
    wait_for("console input", lambda: guest.shell(
        "sudo journalctl -b -u bcon@tty2 --no-pager | grep 'VT acquired' || true").strip(), 10)
    wait_for("Caps Lock restored", lambda: caps() == ["1"], 5)
    guest.qmp("device_add", driver="usb-kbd", id="second")
    wait_for("both keyboards locked", lambda: caps() == ["1", "1"], 8)
    guest.qmp("device_del", id="second")
    wait_for("original keyboard still locked", lambda: caps() == ["1"], 8)
    guest.key("caps_lock")
    wait_for("Caps Lock off", lambda: caps() == ["0"], 5)
    print("PASS lock LEDs after VT switch and hotplug", flush=True)
    image_probe(guest)
    helper = int(guest.shell(f"pgrep -P {pid} -u tester -f -- --open-session-images"))
    for name in ("worker.py", "scenarios.py"):
        guest.shell(f"cat >{name}", (HERE / name).read_bytes())
    guest.shell("""cat >frames <<'END'
python3 -c 'from worker import run; run("console-media")' && touch frames.ok
END""")
    guest.keys("b a s h spc f r a m e s ret")
    wait_for("paste key", lambda: guest.shell("test ! -e paste.ready || echo ok").strip(), 10)
    guest.key("ctrl", "v")
    guest.expect("shared", lambda im: image_bars(im, "kitty"))
    guest.key("ret")
    guest.expect("recovered", lambda im: bars(im.crop((8, 8, 40, 32)), reverse=True, minimum=350))
    guest.key("ret")
    wait_for("frame cleanup", lambda: guest.shell("test ! -O frames.ok || echo ok").strip(), 10)
    # Exercise the real watcher. The probe must stay blocked across a
    # malformed save, then recover once a valid configuration is written.
    guest.shell("sudo mkdir -p /etc/bcon")
    for index, (setting, event, allowed) in enumerate((
        ("false", "Config reload complete", False),
        ("[", "Keeping previous configuration", False),
        ("true", "Config reload complete", True),
    )):
        def reload_count():
            return int(guest.shell(
                f"sudo journalctl -b -u bcon@tty2 --no-pager | grep -c '{event}' || true"))
        before = reload_count()
        guest.shell("sudo tee /etc/bcon/new.toml >/dev/null && "
                    "sudo mv /etc/bcon/new.toml /etc/bcon/config.toml",
                    f"[security]\nallow_kitty_remote = {setting}\n".encode())
        wait_for(event, lambda: reload_count() > before, 10)
        guest.shell(f"echo 'python3 probe.py 2>error{index}; echo $? >status{index}' >verify")
        guest.keys("b a s h spc v e r i f y ret")
        wait_for("probe after reload", lambda: guest.shell(
            f"test ! -s status{index} || echo ready").strip(), 10)
        status = int(guest.shell(f"cat status{index}"))
        error = guest.shell(f"cat error{index}")
        if allowed:
            assert status == 0, error
        else:
            assert status == 1 and "casty PNG probe was rejected" in error, error
    print("PASS explicit restriction, invalid reload and recovery", flush=True)
    guest.keys("e x i t ret")
    wait_for("image helper exit", lambda: guest.shell(f"test -d /proc/{helper} || echo gone").strip(), 10)

    def session_removed():
        sessions = guest.shell("loginctl list-sessions --no-legend --no-pager")
        return all(row.split()[0] != session for row in sessions.splitlines() if row.strip())

    wait_for("login session removal", session_removed, 10)
    def prompt():
        return guest.shell(f'pgrep -P {pid} -x "(bcon-prompt|login)" || true').strip()

    wait_for("new login", prompt, 10)
    if shared:
        authenticate(guest, password)
        wait_for("second login", lambda: active_session() not in ("", session), 10)
        second = active_session()
        assert second.isalnum()
        check_shared_shells(guest, second)
        guest.key("ctrl", "shift", "ret")
        guest.shell("sudo tee /etc/bcon/new.toml >/dev/null && "
                    "sudo mv /etc/bcon/new.toml /etc/bcon/config.toml",
                    b"[terminal]\nime = true\n")
        def input_methods():
            return set(guest.shell("pgrep -u tester -x fcitx5 || true").split())
        wait_for("service input method", input_methods, 10)
        previous_ime = input_methods()
        assert previous_ime
        guest.shell(f"sudo loginctl terminate-session {second}")
        wait_for("administrator logout", lambda: not active_session() and prompt(), 12)
        wait_for("private input method shutdown", lambda: previous_ime.isdisjoint(input_methods()), 2)
        assert not guest.shell("pgrep -u tester -f '^-bcon$' || true").strip()
        print("PASS administrative logout closes the shared session", flush=True)
    for key in ("w", "q"):
        previous = prompt()
        guest.key("ctrl", "shift", key)
        wait_for("new prompt on same service", lambda: prompt() not in ("", previous), 8)
    assert guest.shell("systemctl show -p NRestarts --value bcon@tty2").strip() == "0"
    guest.shell("sudo chvt 3 && sudo systemctl stop bcon@tty2", timeout=10)
    assert guest.shell("sudo fgconsole").strip() == "3"
    print("PASS last pane and tab close, service stop on inactive VT", flush=True)
    print("PASS seat0 login, VT switch and logout", flush=True)
    print("PASS Ctrl+V, OSC 52, shared RGB frames, recovery and helper shutdown", flush=True)


def main():
    subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="console-media-", dir=CACHE))
    print(folder, flush=True)
    with machine(folder) as guest:
        try:
            check(guest, "--shared" in sys.argv)
        finally:
            guest.shell("sudo journalctl -b -u bcon@tty2 --no-pager >bcon.log")


if __name__ == "__main__":
    main()
