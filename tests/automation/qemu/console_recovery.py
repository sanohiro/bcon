"""Destructive console checks restricted to disposable KVM overlays."""
import argparse
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import tempfile
import time

from console_media import install_console
from package_guest import authenticate, authenticate_getty
from run import CACHE, ROOT, check_flip_timeouts, machine, wait_for


def banner(guest):
    """Compare literal and merged issue files on the same real VT."""
    sh = guest.shell
    sh(r"""set -e
printf 'debian tty2\nLOCAL\nRUNTIME\nVENDOR\n' | sudo tee /etc/issue
sudo systemctl daemon-reload
sudo chvt 2
sudo systemctl start bcon@tty2""")

    def prompt():
        return sh('pgrep -P "$(systemctl show -p MainPID --value bcon@tty2)" -x bcon-prompt || true').strip()

    wait_for("initial prompt", prompt, 10)
    pid = prompt()
    time.sleep(1)

    def pixels(frame):
        return frame.crop((0, 0, 440, 98)).tobytes()

    expected = pixels(guest.frame("literal"))
    assert len(set(expected)) > 2
    sh(r"""set -e
sudo mkdir -p /etc/issue.d /run/issue.d /usr/lib/issue.d
sudo rm /etc/issue
printf '%s\n' '\S{ID} \l' | sudo tee /run/issue
echo HIDDEN | sudo tee /usr/lib/issue /usr/lib/issue.d/10-a.issue /usr/lib/issue.d/20-b.issue
echo LOCAL | sudo tee /etc/issue.d/10-a.issue
echo RUNTIME | sudo tee /run/issue.d/20-b.issue
echo VENDOR | sudo tee /usr/lib/issue.d/30-c.issue
echo MASKED | sudo tee /usr/lib/issue.d/05-mask.issue
sudo ln -s /dev/null /etc/issue.d/05-mask.issue""")
    guest.key("ctrl", "d")
    wait_for("replacement prompt", lambda: prompt() not in ("", pid), 6)
    time.sleep(1)
    assert pixels(guest.frame("merged")) == expected
    print("PASS issue priority, drop-ins, os-release and VT expansion", flush=True)


def fallback(guest, password, case):
    sh = guest.shell
    oom = case == "oom"
    if case == "missing-autovt":
        # Remove the vendor alias only in this disposable overlay.
        sh("""set -e
test -L /usr/lib/systemd/system/autovt@.service
sudo mv /usr/lib/systemd/system/autovt@.service /run/autovt.saved
sudo systemctl daemon-reload
test "$(systemctl show -p LoadState --value autovt@tty2.service)" = not-found""")
    elif case == "masked-autovt":
        sh("sudo systemctl mask --runtime autovt@tty2.service")
    elif case == "provider-failure":
        # Model kmsconvt's own OnFailure handoff without requiring a second GPU client.
        sh("""set -e
sudo tee /run/systemd/system/testvt@.service
sudo ln -s testvt@.service /run/systemd/system/autovt@.service""", b"""[Unit]
Conflicts=getty@%i.service
OnFailure=getty@%i.service
[Service]
ExecStart=/bin/false
""")
    failure = "MemoryMax=1M\nMemorySwapMax=0" if oom else "ExecStart=\nExecStart=/bin/false"
    sh("""set -e
sudo systemctl daemon-reload
sudo systemd-analyze verify bcon@tty2.service bcon-recovery@tty2.service
systemctl show -p After --value bcon@tty2 | grep -Fw systemd-vconsole-setup.service
sudo chvt 2
sudo systemctl start bcon@tty2
sleep 2
sudo systemctl stop bcon@tty2
test "$(systemctl is-active getty@tty2)" = inactive
sudo systemctl reset-failed bcon@tty2 2>/dev/null || true""")
    if case == "prompt-crash":
        sh("sudo systemctl start bcon@tty2")
        # Repeated failures in the login child must reach the same start
        # limit as a broken renderer. Do not kill the service itself.
        sh("""set -e
sudo timeout 65 bash -c '
set -e
previous=
for i in {1..15}; do
    # pgrep can still see the previous child until bcon reaps it.
    until pid=$(pgrep -P "$(systemctl show -p MainPID --value bcon@tty2)" -x bcon-prompt) &&
          [ "$pid" != "$previous" ]; do sleep .1; done
    kill -KILL "$pid"
    previous=$pid
    sleep .2
done'""")
    elif case in ("crash", "fedora"):
        sh("sudo systemctl start bcon@tty2")
        seen = set()
        def ready():
            pid = sh('pid=$(systemctl show -p MainPID --value bcon@tty2); '
                     'if [ "$pid" -gt 0 ] && pgrep -P "$pid" -x "bcon-prompt|login" >/dev/null; then echo "$pid"; fi').strip()
            if not pid or pid in seen:
                return False
            seen.add(pid)
            return True

        for _ in range(3):
            wait_for("new bcon login prompt", ready, 20)
            sh("sudo systemctl kill --kill-whom=main --signal=KILL bcon@tty2")
    else:
        sh("""set -e
sudo mkdir -p /run/systemd/system/bcon@tty2.service.d
sudo tee /run/systemd/system/bcon@tty2.service.d/test.conf
sudo systemctl daemon-reload
sudo systemctl start bcon@tty2""", f"[Service]\n{failure}\n".encode())
    time.sleep(3)
    assert sh("systemctl is-active getty@tty2 || true").strip() == "inactive"
    if case == "masked-autovt":
        wait_for("masked provider", lambda: sh("systemctl is-failed bcon-recovery@tty2 || true").strip() == "failed")
        sh("systemctl is-failed --quiet bcon@tty2")
        assert sh("systemctl is-active getty@tty2 || true").strip() == "inactive"
        print("PASS masked provider respected", flush=True)
        return
    if case == "fedora":
        wait_for("kmscon fallback", lambda: sh("systemctl is-active kmsconvt@tty2 || true").strip() == "active")
        sh("systemctl is-failed --quiet bcon@tty2")
        assert sh("systemctl show -p NRestarts --value bcon@tty2").strip() == "3"
        time.sleep(2)
        authenticate(guest, password)
        wait_for("kmscon shell", lambda: sh("ps -u tester -o tty=,comm= | grep -E '^pts/[0-9]+ +bash$' || true").strip(), 10)
        sessions = sh("loginctl list-sessions")
        assert any("seat0" in line and "pts/" in line for line in sessions.splitlines()), sessions
        print(sh("rpm -q kmscon"), sessions)
        print("PASS Fedora kmscon login after repeated crashes", flush=True)
        return
    wait_for("getty fallback", lambda: sh("systemctl is-active getty@tty2 || true").strip() == "active")
    sh("systemctl is-failed --quiet bcon@tty2")
    if case == "prompt-crash":
        log = sh("sudo journalctl -b -u bcon@tty2 --no-pager")
        assert log.count("Login child failed five times") == 3
    if case == "provider-failure":
        sh("systemctl is-failed --quiet testvt@tty2")
    if oom:
        assert sh("systemctl show -p Result --value bcon@tty2").strip() == "oom-kill"
    time.sleep(1)
    authenticate(guest, password)
    wait_for("getty shell", lambda: sh("pgrep -u tester -t tty2 -x bash || true").strip(), 10)
    assert "seat0" in sh("loginctl list-sessions | grep tty2")
    assert sh("systemctl show -p NRestarts --value bcon@tty2").strip() == "3"
    print("PASS ordinary stop, bounded retries, same-VT getty login", flush=True)


def soak(guest, password, cycles, interval):
    sh = guest.shell
    sh(r"""set -e
cat >.bash_profile <<'EOF'
[[ -t 0 && -n $XDG_SESSION_ID ]] || return
if mkdir "once-$XDG_SESSION_ID" 2>/dev/null; then
    seq 1 1000
    printf '日本語 test 123\n'
    echo "$XDG_SESSION_ID" >>logins
else
    printf '\033Pq#1;2;100;0;0#1!64~\033\\\n'
    echo "$$" >>panes
    exit
fi
EOF
touch logins panes
sudo systemctl daemon-reload
sudo chvt 2
sudo systemctl start bcon@tty2""")
    pid = int(sh("systemctl show bcon@tty2 -p MainPID --value"))

    def prompt():
        return sh(f"pgrep -P {pid} -x bcon-prompt || true").strip()

    def record(*fields):
        print(*fields, flush=True)
        with (guest.artifacts / "soak.tsv").open("a") as output:
            print(*fields, sep="\t", file=output)

    start = time.monotonic()
    record("cycle", "elapsed_s", "rss_kib", "threads", "fds", "zombies", "pts_sessions", "restarts")
    for i in range(cycles):
        wait_for("login prompt", prompt, 15)
        time.sleep(.4)
        authenticate(guest, password)
        wait_for("login", lambda: int(sh("wc -l <logins")) == i + 1, 15)
        time.sleep(.5)
        for j in range(10):
            guest.key("ctrl", "shift", "ret")
            wait_for("split", lambda: int(sh("wc -l <panes")) == 10*i+j+1, 10)
            time.sleep(.25)
        if i % 5 == 0:
            sh("sudo chvt 3 && sleep .5 && sudo chvt 2")
            time.sleep(.7)
        guest.keys("e x i t ret")
        wait_for("logout", prompt, 15)
        time.sleep(.6)
        sample = sh(f"""set -e
sudo awk '/^(VmRSS|Threads):/ {{print $2}}' /proc/{pid}/status
sudo ls /proc/{pid}/fd | wc -l
ps -eo stat | grep -c '^Z' || true
loginctl list-sessions --no-legend | grep -c 'pts/' || true
systemctl show bcon@tty2 -p NRestarts --value""").split()
        record(i+1, round(time.monotonic()-start, 2), *sample)
        assert len(sample) == 6 and sample[-3:] == ["0"] * 3, sample
        time.sleep(max(0, start+(i+1)*interval-time.monotonic()))


def login_state(guest, service):
    # On tty2 agetty execs login directly. In bcon the prompt child does so.
    return guest.shell(f"""
pid=$(systemctl show -p MainPID --value {service})
[ "$pid" -gt 0 ] || exit 0
if [ "{service}" = bcon@tty2 ]; then
    pid=$(pgrep -P "$pid" -x 'bcon-prompt|login') || exit 0
fi
comm=$(cat /proc/$pid/comm 2>/dev/null) || exit 0
case "$comm" in
    agetty|bcon-prompt) echo prompt ;;
    login)
        mode=$(sudo stty -a -F /proc/$pid/fd/0 2>/dev/null) || exit 0
        if echo "$mode" | grep -qw -- '-echo'; then echo password; else echo retry; fi ;;
esac
""").strip()


def authenticate_cases(guest, service):
    sh = guest.shell
    sh("sudo systemctl daemon-reload && sudo chvt 2")
    for name, setup in [
        ("locked", "passwd -l"),
        ("expired", "chage -E 2001-01-01"),
        ("change", "chage -d 0"),
        ("nologin", "usermod -s /usr/sbin/nologin"),
        ("missing", "usermod -d /home/absent"),
        ("maintenance", None),
        ("valid", "true"),
    ]:
        password = secrets.token_hex(5)
        user = "demo" + name
        sh(f"sudo useradd -m -s /bin/bash {user} && sudo chpasswd", f"{user}:{password}\n".encode())
        sh(f"sudo {setup} {user}" if setup else "sudo touch /etc/nologin")
        sh(f"sudo systemctl reset-failed {service} 2>/dev/null || true; sudo systemctl restart {service}")
        wait_for("username prompt", lambda: login_state(guest, service) == "prompt", 15)
        guest.keys(" ".join(user) + " ret")
        # Debian PAM checks /etc/nologin before requesting a password.
        if name != "maintenance":
            wait_for("password prompt", lambda: login_state(guest, service) == "password", 10)
            guest.keys(" ".join(password) + " ret")

        def shell_started(account=user):
            return sh(f"pgrep -u {account} -x bash || true").strip()

        allowed = name in ("valid", "missing")
        if allowed:
            wait_for("login shell", shell_started, 15)
            assert "seat0" in sh(f"loginctl list-sessions | grep -w {user}")
        else:
            # Echo can return briefly while PAM is still working. Require the
            # account-specific decision before checking the next prompt.
            evidence, expected = {
                "locked": ("authentication failure", ("retry", "prompt")),
                "expired": ("account expired", ("retry", "prompt")),
                "change": ("expired password", ("password",)),
                "nologin": ("session opened", ("prompt",)),
                "maintenance": ("FAILED LOGIN", ("retry", "prompt")),
            }[name]
            wait_for(f"login decision for {name}", lambda account=user, text=evidence: sh(
                f"sudo journalctl -b -t login --no-pager | grep -Fi '{text}' | grep -w {account} || true"
            ).strip(), 15)
            wait_for(f"{expected} after {name}",
                     lambda states=expected: login_state(guest, service) in states, 20)
        sh(f"systemctl is-active --quiet {service}")
        assert bool(shell_started()) == allowed, name
        guest.frame(service + "-" + name)
        sh(f"sudo rm -f /etc/nologin; sudo systemctl stop {service}")
        print("PASS", service, name, flush=True)


def build_fault_binary():
    # Keep the injected failure out of both the checkout and normal build artifacts.
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        tree = Path(directory)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copyfile(ROOT / name, tree / name)
        shutil.copytree(ROOT / "src", tree / "src")
        path = tree / "src/gpu/context.rs"
        source = path.read_text()
        swap = "self.instance\n            .swap_buffers(self.display, self.surface)"
        assert source.count(swap) == 1
        source = source.replace(swap, '''if std::fs::remove_file("/home/tester/fault").is_ok() {
                Err(egl::Error::ContextLost)
            } else { self.instance.swap_buffers(self.display, self.surface) }''')
        create = "self.context = Some(Self::create_context"
        assert source.count(create) == 1
        path.write_text(source.replace(create, '''if std::path::Path::new("/home/tester/block").exists() {
            log::info!("delaying test context creation");
            anyhow::bail!("injected failure");
        }
        ''' + create))
        path = tree / "src/main.rs"
        source = path.read_text()
        flip = "scanout.present(&drm_device, &display_config, frame)\n            })();"
        assert source.count(flip) == 1
        source = source.replace(flip, """if std::fs::remove_file("/home/tester/deny-flip").is_ok() {
                    return Err(std::io::Error::from_raw_os_error(libc::EACCES).into());
                }
                if std::fs::remove_file("/home/tester/busy-flip").is_ok() {
                    log::info!("injecting busy flip");
                    return Err(std::io::Error::from_raw_os_error(libc::EBUSY).into());
                }
                if std::path::Path::new("/home/tester/hold-flip").exists() {
                    log::info!("holding test flip");
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while std::path::Path::new("/home/tester/hold-flip").exists() {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let result = scanout.present(&drm_device, &display_config, frame);
                    log::info!("held flip result: {result:?}");
                    return result;
                }
                """ + flip)
        # Simulate a press already read by libinput but delayed behind a
        # blocked key. The post-recovery SGR check rejects any extra press.
        cancel = "ui.pointer.cancel(tab_mgr.active_terminal());\n            // Input already queued"
        assert source.count(cancel) == 1
        path.write_text(source.replace(cancel, """if std::fs::remove_file("/home/tester/queued-press").is_ok() {
            pending_input.push_back(input::evdev::InputEvent::Mouse(input::MouseEvent::ButtonPress {
                button: input::MouseButton::Left, x: 20.0, y: 20.0, stream: 1, time: 1,
            }));
        }
        """ + cancel))
        path = tree / "src/drm/cursor.rs"
        source = path.read_text()
        move = "flags: DRM_MODE_CURSOR_MOVE,\n            crtc_id: self.crtc_id,"
        assert source.count(move) == 1
        path.write_text(source.replace(move, move.replace("self.crtc_id",
            'if std::fs::remove_file("/home/tester/fail-move").is_ok() { 0 } else { self.crtc_id }')))
        subprocess.run(["cargo", "build", "--locked", "--target-dir", "target"], cwd=tree, check=True)
        subprocess.run(["strip", "target/debug/bcon"], cwd=tree, check=True)
        return (tree / "target/debug/bcon").read_bytes()


def check_drag_recovery(guest):
    """Every interrupted application drag needs exactly one matching release."""
    sh = guest.shell
    for case, y in (("gpu", 200), ("panel", 300), ("tab", 400)):
        sh(": >keys")
        guest.pointer(200, y, "left")
        wait_for("SGR press", lambda: "M" in sh("cat keys"), 5)
        if case == "gpu":
            sh("touch block fault queued-press")
            guest.key("h")
            wait_for("second loss", lambda: "delaying test context" in sh("tail -3 bcon.log"), 8)
        elif case == "panel":
            guest.key("ctrl", "shift", "n")
        else:
            guest.key("ctrl", "shift", "t")
        guest.pointer(200, y, "left", False)
        if case == "gpu":
            sh("test ! -e queued-press && rm block")
            wait_for("second restore", lambda: sh("grep -c 'Restored EGL context' bcon.log").strip() == "2", 8)
        elif case == "panel":
            guest.key("esc")
        guest.pointer(350, y)
        guest.key("q")
        wait_for("post-drag input", lambda: "q" in sh("cat keys"), 5)
        data = sh("cat keys")
        assert re.fullmatch(r'\x1b\[<(0;\d+;\d+)Mh?\x1b\[<\1mq', data), (case, repr(data))
        print("PASS matching SGR release after", case, flush=True)


def rootless(guest, password, case):
    sh = guest.shell
    if case == "gpu":
        # The retry comparisons include the software pointer. A VT resume
        # shows it again, so keep it visible across the intervening keys.
        sh("printf '\n[mouse]\nhide_when_typing = false\n' >>.config/bcon/config.toml")
    if case in ("direct", "direct-crash"):
        sh("touch direct")
    sh(r"""set -e
cat >.bash_profile <<'EOF'
[[ $- == *i* ]] || return
if [[ $(tty) == /dev/tty2 ]]; then
    export SHELL=/bin/bash RUST_LOG=info
    if [[ -e direct ]]; then
        stty -g >tty-before
        /usr/local/bin/bcon 2>bcon.log
        stty -g >tty-after
        echo $$ >returned
        read -r line
        echo "$line" >parent-input
        exit
    fi
    exec /usr/local/bin/bcon 2>bcon.log
fi
printf '\033[?1002h\033[?1006h\033[?25l\033[48;2;20;170;80m\033[2J\033[HSTATIC 日本語 😀'
while IFS= read -rsn1 k; do
    printf %s "$k" >>keys
    if [[ $k == f || $k == h ]]; then printf '\033[H\033[7mSTATIC\033[27m'; else printf '\033[HSTATIC'; fi
done
EOF
cp .bash_profile .bashrc
sudo systemctl restart getty@tty2
sudo chvt 2""")
    authenticate_getty(guest, password)
    guest.expect("before", lambda im: im.getpixel((200, 200)) == (20, 170, 80))
    pid = int(sh("pgrep -u tester -x bcon"))
    shell = sh(f"pgrep -P {pid} -x bash")
    guest.key("a")
    wait_for("original input", lambda: sh("cat keys 2>/dev/null || true") == "a", 5)
    if case == "gpu":
        time.sleep(.5)
        before = guest.frame("original")
        # Lose DRM master between rendering and submitting a real flip.
        sh("touch hold-flip")
        guest.key("f")
        wait_for("held flip", lambda: "holding test flip" in sh("tail bcon.log"), 5)
        sh("sudo timeout 5 chvt 3 && sleep .3 && rm hold-flip")
        wait_for("seat disabled", lambda: "libseat: session disabled" in sh("tail bcon.log"), 5)
        sh("sudo chvt 2")
        text = (0, 0, 120, 48)
        guest.expect("flip-restored", lambda im: im.crop(text).tobytes() != before.crop(text).tobytes()
                     and im.getpixel((200, 200)) == (20, 170, 80))
        inverted = guest.frame("inverted")
        log = sh("cat bcon.log")
        assert "held flip result: Err(" in log and "os error 13" in log
        assert "Display presentation failed" not in log
        # The same errno on the foreground VT must still trigger recovery.
        sh("touch deny-flip")
        guest.key("g")
        wait_for("foreground denial", lambda: "Display presentation failed" in sh("tail bcon.log"), 5)
        guest.expect("foreground-retry", lambda im: im.tobytes() == before.tobytes())
        sh("touch busy-flip")
        guest.key("h")
        wait_for("busy flip", lambda: "injecting busy flip" in sh("tail bcon.log"), 5)
        guest.expect("busy-retry", lambda im: im.tobytes() == inverted.tobytes())
        sh("touch block fault")
        guest.key("b")
        wait_for("failed recreate", lambda: "delaying test context" in sh("tail bcon.log"), 8)
        guest.key("x")  # A blind keystroke must not reach the shell.
        # More than a PTY queue and several parser budgets. The writer
        # must finish while EGL is still unavailable. NUL preserves pixels.
        sh(f'timeout 5 dd if=/dev/zero bs=64K count=16 status=none '
           f'of=/dev/$(ps -p {int(shell)} -o tty=)')
        sh("rm block")
        wait_for("EGL recovery", lambda: "Restored EGL context" in sh("tail -50 bcon.log"), 8)
        guest.expect("repainted", lambda im: im.tobytes() == before.tobytes())
        sh("sudo chvt 3; sleep .7; sudo chvt 2")
        guest.expect("restored", lambda im: im.tobytes() == before.tobytes())
        assert sh(f"pgrep -P {pid} -x bash") == shell
        guest.key("d")
        wait_for("post-recovery input", lambda: sh("cat keys") == "afghbd", 5)
        check_drag_recovery(guest)
    elif case == "cursor":
        assert "Hardware cursor enabled" in sh("cat bcon.log")
        sh("touch fail-move")
        guest.pointer(300, 250)
        wait_for("cursor fallback", lambda: "Hardware cursor update failed" in sh("tail bcon.log"), 5)
        guest.expect("software", lambda im: im.crop((290, 240, 310, 260)).getextrema()[0][1] > 200)
        original = guest.frame()
        guest.pointer(500, 350)
        guest.expect("moved", lambda im: im.crop((490, 340, 510, 360)).getextrema()[0][1] > 200
                     and im.crop((290, 240, 310, 260)).getextrema()[0][1] < 50)
        # Cycle through more positions than the retained buffer history.
        # Include margins and a pointer clipped by two display edges.
        for i, (x, y) in enumerate([(700, 550), (950, 750), (0, 799), (640, 2), (12, 200)]):
            guest.pointer(x, y)
            guest.expect(f"pointer-{i}", lambda im: im.crop(
                (max(x - 3, 0), max(y - 3, 0), x + 4, y + 4)).getextrema()[0][1] > 200)
        guest.pointer(300, 250)
        guest.expect("pointer-return", lambda im: im.tobytes() == original.tobytes())
        assert sh(f"pgrep -P {pid} -x bash") == shell
    elif case in ("direct", "direct-crash"):
        parent = sh(f"ps -p {pid} -o ppid=").strip()
        signal = "TERM" if case == "direct" else "KILL"
        sh(f"kill -{signal} {pid}")
        wait_for("original shell", lambda: sh("cat returned 2>/dev/null || true").strip() == parent, 10)
        sh("cmp tty-before tty-after")
        guest.keys("o k ret")
        wait_for("shell input", lambda: sh("cat parent-input 2>/dev/null || true").strip() == "ok", 5)
    elif case in ("logind", "exec-crash"):
        if case == "logind":
            sh("sudo systemctl restart systemd-logind")
        else:
            sh(f"kill -KILL {pid}")
        wait_for("return to getty", lambda: not sh(f"ps -p {pid} -o pid= || true").strip(), 10)
        if case == "logind":
            assert "Seat control lost" in sh("cat bcon.log")
        assert sh("systemctl show -p InvocationID --value bcon-recovery@tty2").strip() == ""
        wait_for("fresh login", lambda: sh("pgrep -t tty2 -x agetty || true").strip(), 10)
        authenticate(guest, password)
        guest.expect("again", lambda im: im.getpixel((200, 200)) == (20, 170, 80))
        guest.key("b")
        wait_for("new input", lambda: sh("cat keys") == "ab", 5)
    else:
        sh(f"sudo prlimit --pid {pid} --nofile=12:")
        guest.key("ctrl", "shift", "ret")
        wait_for("EMFILE", lambda: "EMFILE" in sh("tail bcon.log"), 8)
        sh(f"sudo prlimit --pid {pid} --nofile=1024:")
        sh("sudo mount -t tmpfs -o size=1m tmpfs /tmp && "
           "sudo dd if=/dev/zero of=/tmp/full bs=1M count=1")
        guest.key("b")
        sh("sleep .5; sudo chvt 3; sleep .6")
        guest.key("c")
        sh("sudo chvt 2; sleep 1")
        guest.key("d")
        wait_for("input after VT switch", lambda: sh("cat keys") == "abd", 5)
        assert sh(f"pgrep -P {pid} -x bash") == shell
    print("PASS", case, flush=True)


VT_RESUME_DELAYS = ("0", ".05", ".1", ".2")


def leave_during_resume(guest):
    # The pointer session on tty2 uses libseat. Only the service handles
    # VT_RELDISP itself, so exercise it on a separate VT in this overlay.
    sh = guest.shell
    sh("""set -e
sudo systemctl daemon-reload
sudo systemctl mask --runtime --now getty@tty4
sudo chvt 4
sudo systemctl start bcon@tty4""")
    journal = "sudo journalctl -b -u bcon@tty4 --no-pager"
    wait_for("VT display", lambda: "display active" in sh(journal), 10)
    guest.expect("vt-service", lambda im: im.crop((0, 0, 640, 160)).getbbox())
    sh("sudo chvt 3 && sleep .5")
    for delay in VT_RESUME_DELAYS:
        sh(f"set -e; sudo chvt 4; sleep {delay}; sudo chvt 3; sleep .5")
    log = sh(journal)
    (guest.artifacts / "vt-service.log").write_text(log)
    assert "Failed to acknowledge VT release" not in log, "VT release failed"
    assert log.count("VT released") == len(VT_RESUME_DELAYS) + 1, "missing VT release"
    sh("sudo systemctl stop bcon@tty4")
    print("PASS leaving the VT while it resumes", flush=True)


def pointer_checks(guest, password, case):
    """Check real libinput end events, including unplug before finger lift."""
    from console_sleep import suspend
    sh = guest.shell
    if case == "tabs":
        sh("mkdir -p .config/bcon; printf '[font]\nemoji = \"Noto Color Emoji\"\n[keyboard]\nrepeat_delay = 200\nrepeat_rate = 200\n[keybinds]\nmove_tab_left = \"ctrl+alt+pageup\"\nmove_tab_right = [\"ctrl+alt+pagedown\"]\n' >.config/bcon/config.toml; touch long_titles")
    elif case == "routing":
        sh("mkdir -p .config/bcon; printf '[keyboard]\nrepeat_delay = 150\nrepeat_rate = 0\n[mouse]\nhide_when_typing = true\n[keybinds]\ntoggle_last_pane = \"ctrl+shift+r\"\ndetach_pane = \"ctrl+alt+t\"\njoin_tab_right = \"ctrl+alt+h\"\njoin_tab_down = [\"ctrl+alt+j\"]\ntoggle_split_orientation = \"ctrl+alt+o\"\n' >.config/bcon/config.toml; touch routing")
    sh("sudo modprobe uinput && cat >touchpad.py", Path(__file__).with_name("touchpad.py").read_bytes())
    sh(r"""set -e
cat >.bash_profile <<'EOF'
[[ $- == *i* ]] || return
if [[ $(tty) == /dev/tty2 ]]; then
    export SHELL=/bin/bash RUST_LOG=info
    exec /usr/local/bin/bcon 2>bcon.log
fi
printf '\033[?25l\033[?1002h\033[?1006h\033[2J\033[HPOINTER'
stty raw -echo
if [[ ! -s pids && -e routing ]]; then printf '\033]22;text\a'; fi
if [[ -e routing ]]; then printf '\033[?1003h'; exec 3>>events.$$; else exec 3>>events; fi
if [[ -e long_titles ]]; then
    if [[ -s pids ]]; then printf '\033]2;abcdefghijklmnopqrstuvwxyz1234567890\a'
    else printf '\033]2;👩‍💻が日本語の長いタブタイトルです\a'; fi
fi
echo $$ >>pids
while IFS= read -rsn1 k; do
    if [[ $k == p ]]; then printf '\033[?1016h'; continue; fi
    if [[ $k == c ]]; then printf '\033[?1016l'; continue; fi
    if [[ $k == z ]]; then printf '\033[?1002l'; continue; fi
    if [[ $k == a ]]; then echo "$$ $(stty size)" >>state; else printf %s "$k" >&3; fi
done
EOF
cp .bash_profile .bashrc
touch pids events state
sudo systemctl restart getty@tty2
sudo chvt 2""")
    authenticate_getty(guest, password)
    wait_for("pointer reader", lambda: sh("cat pids").strip(), 10)
    # The shell can start before the first modeset. Input is intentionally
    # suppressed until the initial display is active.
    wait_for("initial display", lambda: "display active" in sh("cat bcon.log"), 10)

    def click(button="left"):
        for down in (True, False):
            guest.qmp("input-send-event", events=[{"type": "btn", "data": {
                "button": button, "down": down}}])
            time.sleep(.025)

    def state():
        sh(": >state")
        guest.key("a")
        wait_for("focused PTY and dimensions", lambda: sh("cat state").strip(), 6)
        return tuple(map(int, sh("cat state").split()))

    if case == "routing":
        # Send no absolute motion with the wheel. Motion would also unhide
        # the cursor and mask failures on a stationary mouse.
        box = (290, 240, 310, 260)
        guest.pointer(300, 250)
        guest.expect("shown", lambda im: im.crop(box).getextrema()[0][1] > 200)
        # The app requests an I-beam. The modal panel owns the pointer
        # until dismissed, even without motion over the blank background.
        def white_pixels(im, area=box):
            return sum(im.crop(area).getchannel("R").histogram()[201:])
        guest.expect("text-pointer", lambda im: 0 < white_pixels(im) < 35)
        guest.key("ctrl", "shift", "n")
        guest.expect("panel-pointer", lambda im: white_pixels(im) > 40)
        guest.key("esc")
        guest.expect("pointer-restored", lambda im: 0 < white_pixels(im) < 35)
        print("PASS notification panel takes and restores pointer shape", flush=True)
        guest.keys("left f1 ctrl+l alt+x")
        shortcut_visible = guest.frame("shortcuts").crop(box).getextrema()[0][1] > 200
        guest.pointer(301, 250)
        left = int(sh("cat pids"))
        sh(f": >events.{left}")
        guest.key("ctrl", "shift", "r")
        wait_for("unsplit binding forwarded", lambda: sh(f"od -An -tx1 events.{left}").strip() == "12", 5)
        sh(f": >events.{left}")
        guest.qmp("send-key", keys=[{"type": "qcode", "data": "b"}], **{"hold-time": 500})
        time.sleep(.65)
        held = sh(f"cat events.{left}")
        assert shortcut_visible and held == "b", (shortcut_visible, len(held))
        print("PASS shortcuts keep the pointer visible and zero repeat sends one press", flush=True)
        guest.expect("typing", lambda im: im.crop(box).getextrema()[0][1] < 50)
        for down in (True, False):
            guest.qmp("input-send-event", events=[{"type": "btn", "data": {
                "button": "wheel-up", "down": down}}])
        wait_for("wheel report", lambda: "<64;" in sh(f"cat events.{left}"), 5)
        guest.expect("wheel", lambda im: im.crop(box).getextrema()[0][1] > 200)
        print("PASS stationary wheel after typing", flush=True)

        guest.key("ctrl", "shift", "ret")
        wait_for("split", lambda: int(sh("wc -l <pids")) == 2, 6)
        original = state()
        right = original[0]
        assert right != left
        guest.key("ctrl", "alt", "t")
        detached = state()
        assert detached[0] == right and detached[2] > original[2] and detached[1] < original[1], detached
        guest.frame("detached")
        guest.key("ctrl", "pgup")
        assert state()[0] == left
        guest.key("ctrl", "pgdn")
        guest.key("ctrl", "alt", "j")
        pid, rows, cols = state()
        assert pid == right and rows < original[1] and cols > original[2]
        guest.key("ctrl", "alt", "t")
        guest.key("ctrl", "alt", "h")
        assert state() == original and int(sh("wc -l <pids")) == 2
        print("PASS detach and join right or down without restarting either PTY", flush=True)
        guest.key("ctrl", "alt", "o")
        pid, rows, cols = state()
        assert pid == right and rows < original[1] and cols > original[2]
        guest.expect("horizontal-line", lambda im: im.getpixel((320, 400))[:3] == (76, 76, 89))
        guest.pointer(320, 400)
        guest.expect("vertical-resize", lambda im: white_pixels(im, (310, 390, 330, 410)) == 39)
        guest.key("ctrl", "alt", "o")
        assert state() == original
        print("PASS split orientation preserves PTY and restores dimensions", flush=True)
        for expected in (left, right):
            guest.key("ctrl", "shift", "r")
            assert state()[0] == expected
        print("PASS previous pane binding switches input back and forth", flush=True)
        guest.pointer(950, 180)
        sh(f": >events.{left}; : >events.{right}")
        guest.pointer(150, 160)
        guest.pointer(250, 160)
        reports = sh(f"cat events.{left}")
        cols = list(map(int, re.findall(r'\x1b\[<35;(\d+);\d+M', reports)))
        assert len(cols) >= 2 and 1 < cols[0] < cols[-1], repr(reports)
        assert not sh(f"cat events.{right}") and state()[0] == right
        print("PASS hover follows the pane under the pointer without taking focus", flush=True)
        sh(f": >events.{left}; : >events.{right}")
        for down in (True, False):
            guest.pointer(640, 160, "left", down)
        assert not sh(f"cat events.{left} events.{right}"), "divider leaked to a PTY"
        guest.pointer(880, 200, "left")
        guest.pointer(150, 160)
        over_left = (140, 150, 160, 170)
        guest.expect("drag-pointer", lambda im: white_pixels(im, over_left) > 40)
        guest.pointer(150, 160, "left", False)
        guest.expect("hover-pointer", lambda im: 0 < white_pixels(im, over_left) < 35)
        assert not sh(f"cat events.{left}")
        reports = sh(f"cat events.{right}")
        assert "<32;1;" in reports and reports.endswith("m"), repr(reports)
        print("PASS drag remains in the original pane", flush=True)

        guest.pointer(880, 200, "left")
        sh(f": >events.{left}; : >events.{right}")
        guest.pointer(150, 160, "right")
        guest.pointer(150, 160, "left", False)
        for down in (True, False):
            guest.pointer(150, 160, "wheel-up", down)
        guest.pointer(150, 160, "right", False)
        reports = sh(f"cat events.{right}")
        assert not sh(f"cat events.{left}"), "second button or wheel reached the hovered pane"
        assert re.findall(r'\x1b\[<(0|2|64);1;\d+([Mm])', reports) == [
            ("2", "M"), ("0", "m"), ("64", "M"), ("2", "m")], repr(reports)
        assert state()[0] == right
        print("PASS drag owns additional buttons and wheel until the last release", flush=True)

        # Drag the gap, not an application cell. The preview must not reflow
        # the PTY. Escape cancels without reaching either application.
        before = state()
        guest.pointer(640, 160)
        guest.expect("resize-hover", lambda im: white_pixels(im, (630, 150, 650, 170)) == 39)
        for cancel in (True, False):
            guest.pointer(640, 160, "left")
            sh(f": >events.{left}; : >events.{right}")
            guest.pointer(800, 160)
            guest.expect("resize-preview", lambda im: any(
                im.getpixel((x, 320))[:3] == (102, 153, 255) for x in range(797, 804)))
            assert sh(f"stty size </proc/{right}/fd/0").strip() == f"{before[1]} {before[2]}"
            if cancel:
                guest.key("esc")
            guest.pointer(800, 160, "left", False)
            after = state()
            assert after[:2] == before[:2] and (after == before if cancel else after[2] < before[2])
            assert not sh(f"cat events.{left} events.{right}"), "divider drag leaked to a PTY"
        guest.expect("resized", lambda im: im.getpixel((800, 320))[:3] == (76, 76, 89))
        click()
        click()
        assert state() == before, "double-click did not restore equal panes"
        guest.expect("resize-reset", lambda im: im.getpixel((640, 320))[:3] == (76, 76, 89))
        print("PASS divider preview, Escape, resize, reset and PTY isolation", flush=True)

        # Remove the PS/2 mouse first. The USB tablet must keep the cursor
        # visible until it too is unplugged. Replug without sending motion.
        guest.pointer(300, 250)
        sh("sudo modprobe -r psmouse; sudo udevadm settle")
        guest.expect("tablet-only", lambda im: im.crop(box).getextrema()[0][1] > 200)
        guest.qmp("device_del", id="bcon_tablet")
        wait_for("no pointing device", lambda: not sh("ls /dev/input/mouse* 2>/dev/null || true").strip(), 8)
        guest.expect("no-pointer", lambda im: im.crop(box).getextrema()[0][1] < 50)
        guest.qmp("device_add", driver="usb-tablet", id="replacement")
        guest.expect("pointer-back", lambda im: im.crop(box).getextrema()[0][1] > 200)
        assert state()[0] == right
        print("PASS cursor visibility across pointer removal and reconnect", flush=True)

        # Keep one writer open across two valid TOML fragments. The first
        # fragment alone would reset the mouse and pane bindings to defaults.
        during = sh("""set -e
cfg=.config/bcon/config.toml
sed '/hide_when_typing/a hide_after_ms = 650' "$cfg" >next.toml
exec 4>"$cfg"
head -n 3 next.toml >&4
sleep .5
grep 'Config file change detected' bcon.log || true
tail -n +4 next.toml >&4
exec 4>&-""")
        assert not during.strip(), f"reloaded incomplete settings: {during}"
        wait_for("idle hide enabled", lambda: "Config reload complete" in sh("cat bcon.log"), 5)
        print("PASS config reload waits for the writer to close", flush=True)
        idle_box = (890, 240, 910, 260)
        guest.pointer(900, 250, "left")
        time.sleep(.85)
        assert white_pixels(guest.frame("idle-held"), idle_box) > 40
        guest.pointer(900, 250, "left", False)
        assert white_pixels(guest.frame("idle-released"), idle_box) > 40
        guest.expect("idle-hidden", lambda im: white_pixels(im, idle_box) == 0)
        for down in (True, False):
            guest.qmp("input-send-event", events=[{"type": "btn", "data": {
                "button": "wheel-up", "down": down}}])
        guest.expect("idle-wheel", lambda im: white_pixels(im, idle_box) > 40)
        guest.expect("idle-again", lambda im: white_pixels(im, idle_box) == 0)
        sh("sed -i '/hide_after_ms/d' .config/bcon/config.toml")
        guest.expect("idle-disabled", lambda im: white_pixels(im, idle_box) > 40)
        print("PASS pointer idle timeout, held drag, wheel and config reload", flush=True)
        return

    if case == "tabs":
        w, h = guest.frame().size
        count = w // 200 + 2
        for i in range(2, count + 1):
            guest.key("ctrl", "shift", "t")
            wait_for("new tab", lambda: int(sh("wc -l <pids")) == i, 6)
        pids = list(map(int, sh("cat pids").split()))
        for i in (0, count - 1):
            x = round(w * (i + .5) / count)
            guest.pointer(x, h - 10, "left")
            guest.pointer(x, h - 10, "left", False)
            assert state()[0] == pids[i], i
            guest.pointer(50, 100)
            guest.expect(f"tab-{i}", lambda im: im.getpixel((x, h - 1))[:3] == (102, 153, 255))
        # The joined emoji belongs to two cells after the "1:" prefix.
        label = guest.frame("joined-title").crop((30, h - 24, 50, h - 4)).convert("RGB")
        assert sum(n for n, rgb in label.getcolors(400) if max(rgb) - min(rgb) > 90) > 15
        print("PASS joined emoji, overflowing tab titles, hit testing and active indicator", flush=True)
        sh(": >events")
        # Reordering keeps keyboard focus with the tab, including when
        # starting a drag by selecting a different tab.
        slot = lambda i: round(w * (i + .5) / count)
        for key, index in (("pgdn", count - 1), ("pgup", count - 2), ("pgdn", count - 1)):
            guest.key("ctrl", "alt", key)
            assert state()[0] == pids[-1]
            guest.expect("move-" + key, lambda im: im.getpixel((slot(index), h - 1))[:3] == (102, 153, 255))
        for cancel in (True, False):
            guest.pointer(slot(1), h - 10, "left")
            guest.pointer(slot(4), h - 10)
            guest.expect("tab-drop", lambda im: im.getpixel((slot(4), h - 2))[:3] == (102, 153, 255))
            if cancel:
                guest.key("esc")
            guest.pointer(slot(4), h - 10, "left", False)
            assert state()[0] == pids[1]
            target = 1 if cancel else 4
            guest.expect(f"dropped-{target}", lambda im: im.getpixel((slot(target), h - 1))[:3] == (102, 153, 255))
        guest.key("ctrl", "pgup")
        assert state()[0] == pids[4], "intervening tabs lost their order"
        guest.pointer(slot(4), h - 10, "left")
        guest.pointer(slot(1), h - 10, "left", False)
        assert state()[0] == pids[1]
        for down in (True, False):
            guest.pointer(x, h - 10, "left", down)
        assert state()[0] == pids[-1]
        print("PASS tab reorder, edge, drag, Escape, neighbors and PTY identity", flush=True)
        for button, expected in (("right", -1), ("wheel-down", -1), ("wheel-up", -2)):
            for down in (True, False):
                guest.pointer(x, h - 10, button, down)
            assert state()[0] == pids[expected], button
        sh("cat >wheel.py", Path(__file__).with_name("seat_buttons.py").read_bytes())
        sh("sudo python3 wheel.py tabs")
        assert state()[0] == pids[-4], "horizontal fractions lost across tab switch"
        for expected in (-3, -2):
            for down in (True, False):
                guest.pointer(x, h - 10, "wheel-down", down)
            assert state()[0] == pids[expected]
        print("PASS high-resolution horizontal scroll across tab focus changes", flush=True)
        assert not sh("cat events"), "tab strip input reached the PTY"
        guest.pointer(80, 100, "left")
        guest.pointer(x, h - 10)
        guest.pointer(x, h - 10, "left", False)
        wait_for("drag release on tab strip", lambda: "m" in sh("cat events"), 6)
        reports = sh("cat events")
        assert re.fullmatch(r'\x1b\[<0;\d+;\d+M(?:\x1b\[<32;\d+;\d+M)+\x1b\[<0;\d+;\d+m', reports), repr(reports)
        print("PASS tab scrolling, endpoint, PTY isolation and drag release", flush=True)
        for down in (True, False):
            guest.pointer(50, h - 10, "left", down)
        assert state()[0] == pids[0]
        guest.key("ctrl", "shift", "q")
        assert state()[0] == pids[-2], "closing a tab lost the previous PTY"
        restored_x = round(w * (count - 2.5) / (count - 1))
        guest.expect("tab-restored", lambda im: im.getpixel((restored_x, h - 1))[:3] == (102, 153, 255))
        print("PASS close returns to the most recently used surviving tab", flush=True)
        for key, edge, wrapped in (("pgdn", pids[-1], pids[1]), ("pgup", pids[1], pids[-1])):
            # Start one tab away and keep holding through two repeats.
            if key == "pgup":
                guest.key("ctrl", "pgdn")
            guest.qmp("send-key", keys=[{"type": "qcode", "data": k} for k in ("ctrl", key)],
                      **{"hold-time": 500})
            time.sleep(.75)
            assert state()[0] == edge, key
            guest.key("ctrl", key)
            assert state()[0] == wrapped, key
        print("PASS held tab shortcuts stop at the edge and fresh presses wrap", flush=True)
        return

    def gesture(op):
        sh("sudo python3 touchpad.py " + op)
        time.sleep(.4)
        return state()

    def hold(op):
        sh("sudo rm -f held-touch release-touch; sudo timeout 40 python3 touchpad.py "
           + op + " hold >pad.log 2>&1 </dev/null &")
        wait_for("touch in progress", lambda: sh("test -e held-touch && echo yes || true").strip(), 8)

    def release():
        sh("touch release-touch")
        time.sleep(.7)
        return state()

    first = state()[0]
    guest.key("ctrl", "shift", "t")
    wait_for("new tab", lambda: int(sh("wc -l <pids")) == 2, 8)
    second = state()[0]
    assert first != second
    normal = gesture("swipe")
    assert normal[0] == first
    guest.pointer(80, 120, "left")
    assert gesture("swipe") == normal, "swipe stole an application drag"
    hold("pinch")
    guest.pointer(80, 120, "left", False)
    assert release() == normal, "pinch started during a drag changed the font"
    print("PASS application drag excludes swipe and interrupted pinch", flush=True)
    assert gesture("swipe turn") == normal, "vertical swipe turned into a tab switch"
    assert gesture("swipe unplug") == normal
    enlarged = gesture("pinch")
    assert enlarged[0] == first and enlarged[1] < normal[1]
    assert gesture("pinch unplug") == enlarged
    print("PASS normal and unplugged swipe and pinch", flush=True)
    for op, target in (("swipe", second), ("pinch", first)):
        hold(op)
        guest.key("ctrl", "pgup")
        time.sleep(.4)
        assert release() == (target, *enlarged[1:])
    hold("swipe")
    sh("sudo chvt 3; sleep 1; sudo chvt 2; sleep 1")
    assert release() == enlarged
    hold("pinch")
    suspend(guest, "deep", 0)
    assert release() == enlarged
    print("PASS gesture interruption across tab, VT and suspend", flush=True)
    # The libseat session must keep the selected tab and zoom as well.
    for delay in VT_RESUME_DELAYS:
        sh(f"set -e; sudo chvt 3; sleep .5; sudo chvt 2; sleep {delay}; sudo chvt 3; sleep .5")
    sh("sudo chvt 2 && sleep 1")
    assert state() == enlarged
    print("PASS tab and zoom after rapid VT switches", flush=True)
    guest.key("ctrl", "shift", "n")
    hold("swipe")
    guest.key("esc")
    assert release() == enlarged
    hold("swipe")
    zoomed = gesture("pinch")
    assert zoomed[0] == first and zoomed[1] < enlarged[1]
    assert release() == zoomed
    print("PASS panel dismissal and concurrent touchpads", flush=True)
    # Rapid drag. Coalescing the displayed cursor must not suppress PTY
    # motion reports or change the position of the final button release.
    sh(": >events")
    guest.pointer(60, 100, "left")
    for x in range(80, 701, 20):
        guest.qmp("input-send-event", events=[{"type": "abs", "data": {
            "axis": "x", "value": round(x*32767/guest.display[0])}}])
    guest.pointer(700, 100, "left", False)
    wait_for("drag release", lambda: "m" in sh("cat events"), 6)
    reports = sh("cat events")
    positions = re.findall(r"\x1b\[<32;(\d+);(\d+)M", reports)
    assert len(positions) == 32, repr(reports)
    assert all(int(a[0]) < int(b[0]) and a[1] == b[1] for a, b in zip(positions, positions[1:]))
    col, row = positions[-1]
    assert reports.endswith(f"\x1b[<0;{col};{row}m"), repr(reports)
    print("PASS ordered drag and final release", flush=True)
    # Three samples in one pixel, followed by one in the next pixel.
    guest.key("p")
    sh(": >events")
    guest.pointer(100, 100, "left")
    for x in (103.2, 103.4, 103.6, 104.2):
        guest.pointer(x, 100)
    guest.pointer(104.2, 100, "left", False)
    wait_for("pixel drag release", lambda: "m" in sh("cat events"), 6)
    reports = sh("cat events")
    pixels = re.findall(r"\x1b\[<32;(\d+);(\d+)M", reports)
    assert len(pixels) == 2 and int(pixels[1][0]) == int(pixels[0][0]) + 1, repr(reports)
    guest.key("c")
    print("PASS distinct SGR pixel positions within one cell", flush=True)
    sh("cat >flood.py", Path(__file__).with_name("seat_buttons.py").read_bytes())
    sh(": >events; sudo python3 flood.py wheel")
    wait_for("completed wheel notches", lambda: sh("cat events").count("M") >= 2, 5)
    assert re.fullmatch(r'(\x1b\[<64;\d+;\d+M)\1', sh("cat events"))
    print("PASS high-resolution wheel across device change", flush=True)
    pid = int(sh("pgrep -u tester -x bcon"))
    sh(f": >events; sudo python3 flood.py {pid}")
    wait_for("release after evdev queue overflow", lambda: "m" in sh("cat events"), 6)
    guest.pointer(350, 200)
    reports = sh("cat events")
    assert re.fullmatch(r'\x1b\[<0;\d+;\d+M(?:\x1b\[<32;\d+;\d+M)*\x1b\[<0;\d+;\d+m', reports), repr(reports[:200])
    assert state() == zoomed
    print("PASS input after burst and recovery of lost button release", flush=True)

    # Local selection. A second click in another tab must not select a word.
    for _ in range(2):
        guest.key("z")
        guest.key("ctrl", "pgup")
    guest.pointer(33, 18)

    box = (8, 8, 80, 28)
    before = guest.frame("before-click").crop(box).tobytes()
    click()
    guest.key("ctrl", "pgup")
    click()
    time.sleep(.5)
    assert guest.frame("cross-tab").crop(box).tobytes() == before
    click()
    click()
    guest.expect("word", lambda im: im.crop(box).tobytes() != before)
    print("PASS double click within one tab only", flush=True)
    for label, buttons in (("interrupted", ("left", "right", "left")), ("fourth", ("left",) * 4)):
        time.sleep(.5)
        for button in buttons:
            click(button)
        time.sleep(.15)
        assert guest.frame(label).crop(box).tobytes() == before, label
    print("PASS interrupted clicks and a fourth click start a fresh selection", flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("case", choices=[
        "banner", "prompt", "fallback", "missing-autovt", "masked-autovt", "provider-failure", "prompt-crash", "crash", "fedora", "oom",
        "soak", "auth", "shared-auth", "getty", "direct", "direct-crash", "exec-crash", "logind", "limits", "gpu", "pointer",
        "routing", "tabs", "cursor",
    ])
    parser.add_argument("--cycles", type=int, default=3)
    parser.add_argument("--interval", type=float, default=0)
    args = parser.parse_args()
    if args.cycles < 1 or args.interval < 0:
        parser.error("choose positive cycles and a nonnegative interval")
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", ROOT / "target"],
                   cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="console-recovery-", dir=CACHE))
    print(folder, flush=True)
    fault = build_fault_binary() if args.case in ("gpu", "cursor") else None
    base = ROOT / "work/rpm/fedora/cache" if args.case == "fedora" else None
    with machine(folder, base=base, bochs=args.case not in ("cursor", "fedora"), display=(1280, 800)) as guest:
        assert guest.qmp("query-kvm")["enabled"], "requires KVM"
        password, _ = install_console(guest, args.case in ("soak", "shared-auth"), "release")
        if args.case == "banner":
            banner(guest)
        elif args.case == "prompt":
            guest.shell("sudo unshare --mount --uts --propagation private python3 -",
                        Path(__file__).with_name("login_prompt.py").read_bytes())
            print("PASS login availability, retry, plain and short hostname prompts", flush=True)
        elif args.case in ("auth", "getty", "shared-auth"):
            authenticate_cases(guest, ("getty" if args.case == "getty" else "bcon") + "@tty2")
        elif args.case in ("direct", "direct-crash", "exec-crash", "logind", "limits", "gpu", "cursor"):
            if fault:
                guest.shell("sudo install -m755 /dev/stdin /usr/local/bin/bcon", fault)
            rootless(guest, password, args.case)
        elif args.case in ("pointer", "routing", "tabs"):
            if args.case == "pointer":
                leave_during_resume(guest)
            pointer_checks(guest, password, args.case)
        elif args.case == "soak":
            try:
                soak(guest, password, args.cycles, args.interval)
            finally:
                guest.shell("sudo journalctl -b -u bcon@tty2 --no-pager >bcon.log")
        else:
            try:
                fallback(guest, password, args.case)
            finally:
                guest.shell("sudo journalctl -b -u bcon@tty2 -u bcon-recovery@tty2 -u kmsconvt@tty2 --no-pager >bcon.log")
    if args.case == "soak":
        check_flip_timeouts(folder / "bcon.log")


if __name__ == "__main__":
    main()
