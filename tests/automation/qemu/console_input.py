"""Check service login timeout and VT keyboard recovery on a disposable guest."""
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

from run import CACHE, ROOT, machine, wait_for


def check(guest):
    subprocess.run(["strip", "-o", guest.tmp / "bcon", ROOT / "target/debug/bcon"], check=True)
    guest.shell("sudo install -Dm755 /dev/stdin /usr/local/bin/bcon", (guest.tmp / "bcon").read_bytes())
    guest.shell("sudo install -m644 /dev/stdin /etc/systemd/system/bcon@.service",
                (ROOT / "bcon@.service").read_bytes())
    password = secrets.token_hex(8)
    guest.shell("sudo chpasswd", f"tester:{password}\n".encode())
    guest.shell("""set -e
printf 'XKBLAYOUT=us\nXKBVARIANT=intl\nXKBOPTIONS=compose:ralt\n' | sudo tee /etc/default/keyboard
sudo mkdir -p /etc/bcon
printf '[terminal]\nime=false\n' | sudo tee /etc/bcon/config.toml
sudo sed -i '/^LOGIN_TIMEOUT/d' /etc/login.defs
echo 'LOGIN_TIMEOUT 8' | sudo tee -a /etc/login.defs
sudo mkdir -p /run/udev/rules.d
echo 'SUBSYSTEM=="input", KERNEL=="event*", ENV{ID_INPUT_KEYBOARD}=="1", ENV{LIBINPUT_IGNORE_DEVICE}="1"' | sudo tee /run/udev/rules.d/99-test.rules
sudo udevadm control --reload
sudo udevadm trigger --subsystem-match=input
sudo udevadm settle
sudo systemctl daemon-reload
sudo systemctl mask --runtime --now getty@tty2
sudo chvt 2
sudo systemctl start bcon@tty2""")
    journal = "sudo journalctl -b -u bcon@tty2 --no-pager"

    def prompt():
        return guest.shell('pid=$(systemctl show -p MainPID --value bcon@tty2); '
                           'pgrep -P "$pid" -x bcon-prompt || true').strip()

    wait_for("bcon-prompt", prompt, 10)
    original = prompt()
    wait_for("kernel input", lambda: "VT keyboard input enabled" in guest.shell(journal), 5)
    time.sleep(1)
    guest.keys("t e s")
    time.sleep(9)
    guest.frame("prefix")
    assert prompt() == original
    guest.key("ctrl", "alt", "f3")
    wait_for("kernel VT switch", lambda: guest.shell("sudo fgconsole").strip() == "3", 5)
    guest.shell("sudo chvt 2")
    wait_for("VT acquired", lambda: "VT acquired" in guest.shell(journal), 5)
    guest.shell("sudo rm /run/udev/rules.d/99-test.rules && sudo udevadm control --reload")
    guest.qmp("device_add", driver="usb-kbd", id="working")
    wait_for("libinput restored", lambda: "VT keyboard input disabled" in guest.shell(journal), 8)
    guest.keys("t e r ret")
    time.sleep(1)
    guest.keys(" ".join(password) + " ret")
    wait_for("single delivery across input switch", lambda: guest.shell(
        "ps -u tester -o tty=,comm= | grep -E '^pts/[0-9]+ +bash$' || true").strip(), 10)
    print("PASS username wait, kernel input, VT switch and USB recovery", flush=True)
    guest.shell("echo 'stty -a > settings; read -r value; echo $value > composed' >check")
    guest.keys("b a s h spc c h e c k ret")
    wait_for("terminal settings", lambda: guest.shell("test ! -s settings || echo ok").strip())
    settings = guest.shell("cat settings").split()
    assert {"iutf8", "iexten", "echoctl", "-ixoff"} <= set(settings), settings
    guest.keys("apostrophe e alt_r o e ret")
    wait_for("composed input", lambda: guest.shell("test ! -e composed || cat composed").strip() == "éœ", 5)
    print("PASS XKB layout, dead key and Compose", flush=True)
    guest.shell("echo 'touch waiting; read -r value; echo $value > held' >hold")
    guest.keys("b a s h spc h o l d ret")
    wait_for("reader ready", lambda: guest.shell("test ! -e waiting || echo ok").strip(), 5)

    def shift(down):
        guest.qmp("input-send-event", events=[{"type": "key", "data": {
            "down": down, "key": {"type": "qcode", "data": "shift"}}}])

    def keyboards():
        return len(guest.shell("cat /sys/class/leds/*::capslock/brightness").split())

    count = keyboards()
    shift(True)
    time.sleep(.2)
    guest.qmp("device_add", driver="usb-kbd", id="temporary")
    wait_for("additional keyboard", lambda: keyboards() == count + 1, 8)
    time.sleep(.4)
    guest.qmp("device_del", id="temporary")
    wait_for("keyboard unplug", lambda: keyboards() == count, 8)
    time.sleep(.4)
    guest.key("a")
    shift(False)
    guest.keys("b ret")
    wait_for("held Shift survives unrelated unplug", lambda: guest.shell(
        "test ! -e held || cat held").strip() == "Ab", 5)
    print("PASS held Shift across unrelated keyboard removal", flush=True)
    guest.keys("e x i t ret")
    wait_for("logout", prompt, 10)
    time.sleep(1)
    original = prompt()
    guest.keys("t e s t e r ret")
    wait_for("login started", lambda: not prompt(), 4)
    wait_for("authentication timeout", lambda: prompt() not in ("", original), 14)
    print("PASS authentication timeout still enforced", flush=True)


if __name__ == "__main__":
    subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="console-input-", dir=CACHE))
    print(folder, flush=True)
    with machine(folder) as vm:
        try:
            check(vm)
        finally:
            vm.shell("sudo journalctl -b -u bcon@tty2 --no-pager >bcon.log")
