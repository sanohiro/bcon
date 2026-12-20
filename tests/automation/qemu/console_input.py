"""Check service login timeout and VT keyboard recovery on a disposable guest."""
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time

from run import CACHE, ROOT, machine, wait_for


def check(guest):
    subprocess.run(["strip", "-o", guest.tmp / "bcon", ROOT / "target/debug/bcon"], check=True)
    guest.shell("sudo install -Dm755 /dev/stdin /usr/local/bin/bcon", (guest.tmp / "bcon").read_bytes())
    for unit in ("bcon@.service", "bcon-recovery@.service"):
        guest.shell(f"sudo install -m644 /dev/stdin /etc/systemd/system/{unit}",
                    (ROOT / unit).read_bytes())
    password = secrets.token_hex(8)
    guest.shell("sudo chpasswd", f"tester:{password}\n".encode())
    guest.shell("""set -e
printf 'XKBLAYOUT=us\nXKBVARIANT=intl\nXKBOPTIONS=compose:ralt\n' | sudo tee /etc/default/keyboard
sudo mkdir -p /etc/bcon
printf '[terminal]\nime=false\n[keyboard]\nxkb_layout="bcon-invalid"\nxkb_variant="bcon-invalid"\n' | sudo tee /etc/bcon/config.toml
sudo sed -i '/^LOGIN_TIMEOUT/d' /etc/login.defs
echo 'LOGIN_TIMEOUT 8' | sudo tee -a /etc/login.defs
sudo mkdir -p /run/udev/rules.d
echo 'SUBSYSTEM=="input", KERNEL=="event*", ENV{ID_INPUT_KEYBOARD}=="1", ENV{LIBINPUT_IGNORE_DEVICE}="1"' | sudo tee /run/udev/rules.d/99-test.rules
sudo udevadm control --reload
sudo udevadm trigger --subsystem-match=input
sudo udevadm settle
# Model a distribution where logind starts a different VT provider.
printf '[Service]\\nExecStart=/bin/sleep infinity\\n' | sudo tee /run/systemd/system/testvt@.service
sudo ln -s testvt@.service /run/systemd/system/autovt@.service
sudo systemctl daemon-reload
sudo systemctl mask --runtime --now getty@tty2
sudo chvt 2
sudo systemctl start autovt@tty2
systemctl is-active testvt@tty2
sudo systemctl start bcon@tty2
test "$(systemctl show -p ActiveState --value testvt@tty2)" = inactive""")
    print("PASS alternate VT login provider stopped on tty2", flush=True)
    journal = "sudo journalctl -b -u bcon@tty2 --no-pager"

    def prompt():
        return guest.shell('pid=$(systemctl show -p MainPID --value bcon@tty2); '
                           'pgrep -P "$pid" -x bcon-prompt || true').strip()

    wait_for("bcon-prompt", prompt, 10)
    log = guest.shell(journal)
    assert "Cannot compile configured XKB settings" in log
    assert "Using XKB layout us from /etc/default/keyboard" in log
    original = prompt()
    wait_for("kernel input", lambda: "VT keyboard input enabled" in guest.shell(journal), 5)
    time.sleep(1)
    guest.keys("x y ctrl+c")
    assert prompt() == original
    guest.keys("t e s")
    time.sleep(9)
    guest.frame("prefix")
    assert prompt() == original
    guest.key("ctrl", "alt", "f3")
    wait_for("kernel VT switch", lambda: guest.shell("sudo fgconsole").strip() == "3", 5)
    guest.shell("sudo chvt 2")
    wait_for("VT acquired", lambda: "VT acquired" in guest.shell(journal), 5)
    def caps():
        return guest.shell("cat /sys/class/leds/*::capslock/brightness").split()

    # Set a non-zero default independently of the current lock bits.
    guest.shell("""sudo python3 -c 'import fcntl; fcntl.ioctl(open("/dev/tty2"),0x4b65,0x20)'""")
    guest.key("caps_lock")
    wait_for("kernel Caps Lock", lambda: caps() == ["1"], 4)
    guest.shell("sudo rm /run/udev/rules.d/99-test.rules && sudo udevadm control --reload")
    guest.qmp("device_add", driver="usb-kbd", id="working")
    wait_for("libinput restored", lambda: "VT keyboard input disabled" in guest.shell(journal), 8)
    wait_for("Caps Lock transferred to USB", lambda: caps() == ["1", "1"], 5)
    # Shift cancels Caps Lock for the fourth letter of tester.
    guest.keys("shift+t caps_lock e r ret")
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
    guest.shell("cat >drag", br"""import os, termios, tty
old = termios.tcgetattr(0)
tty.setraw(0)
try:
    os.write(1, b'\033[?1002h\033[?1006h\033[?1004h')
    with open('events', 'wb', buffering=0) as log:
        while True:
            data = os.read(0, 512)
            log.write(data)
            if b'q' in data:
                break
finally:
    os.write(1, b'\033[?1002l\033[?1006l\033[?1004l')
    termios.tcsetattr(0, termios.TCSANOW, old)
""")
    guest.keys("p y t h o n 3 spc d r a g ret")
    wait_for("mouse reader", lambda: guest.shell("test ! -e events || echo ok").strip(), 5)
    time.sleep(.3)

    def button(down):
        guest.qmp("input-send-event", events=[{"type": "btn", "data": {
            "down": down, "button": "left"}}])

    guest.shell("cat >mice && sudo modprobe uinput && sudo python3 mice",
                Path(__file__).with_name("seat_buttons.py").read_bytes())
    wait_for("last mouse unplug releases button", lambda: "m" in guest.shell("cat events"), 4)
    print("PASS one press across two mice, release on last removal", flush=True)
    button(True)
    wait_for("mouse press", lambda: guest.shell("cat events").count("M") == 2, 4)
    guest.shell("sudo chvt 3")
    wait_for("focus out", lambda: "\033[O" in guest.shell("cat events"), 4)
    button(False)
    time.sleep(.3)
    guest.shell("sudo chvt 2")
    wait_for("focus in", lambda: "\033[I" in guest.shell("cat events"), 5)
    guest.key("q")
    wait_for("first key after VT switch", lambda: "q" in guest.shell("cat events"), 4)
    events = guest.shell("cat events")
    pair = r'\x1b\[<(0;\d+;\d+)M\x1b\[<\1m'
    assert re.fullmatch(rf'(?:{pair}){{2}}\x1b\[O\x1b\[Iq', events), repr(events)
    print("PASS VT switch releases application drag once before FocusOut", flush=True)

    guest.keys("e x i t ret")
    wait_for("logout", prompt, 10)
    time.sleep(1)
    def single_prompt():
        def children():
            return guest.shell('pid=$(systemctl show -p MainPID --value bcon@tty2); '
                               'pgrep -P "$pid" -x "bcon-prompt|login" || true').split()
        before = children()
        assert len(before) == 1, before
        guest.keys("ctrl+shift+ret ctrl+shift+d ctrl+shift+t")
        time.sleep(.3)
        assert children() == before

    single_prompt()
    service = "systemctl show -p MainPID --value bcon@tty2"
    renderer = guest.shell(service)
    for _ in range(6):
        original = prompt()
        guest.key("ctrl", "d")
        wait_for("fresh prompt after EOF", lambda: prompt() not in ("", original), 6)
    assert guest.shell(service) == renderer
    print("PASS consecutive EOFs keep the service running", flush=True)
    original = prompt()
    guest.keys("t e s t e r ret")
    wait_for("login started", lambda: not prompt(), 4)
    single_prompt()
    print("PASS no secondary login before authentication", flush=True)
    wait_for("authentication timeout", lambda: prompt() not in ("", original), 14)
    print("PASS authentication timeout still enforced", flush=True)
    guest.key("caps_lock")
    wait_for("USB Caps Lock", lambda: caps() == ["1", "1"], 4)
    guest.qmp("device_del", id="working")
    wait_for("kernel fallback after unplug", lambda: guest.shell(journal).count(
        "VT keyboard input enabled") >= 2, 8)
    flags = guest.shell("""sudo python3 -c 'import fcntl; print(fcntl.ioctl(open("/dev/tty2"),0x4b64,bytes(1))[0])'""")
    assert int(flags) == 0x24, flags
    guest.key("caps_lock")
    wait_for("kernel Caps Lock toggles back off", lambda: caps() == ["0"], 4)
    print("PASS lock transfer back to kernel preserves VT defaults", flush=True)


if __name__ == "__main__":
    subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="console-input-", dir=CACHE))
    print(folder, flush=True)
    with machine(folder) as vm:
        try:
            check(vm)
        finally:
            vm.shell("sudo journalctl -b -u bcon@tty2 --no-pager >bcon.log")
