"""Destructive console checks restricted to disposable KVM overlays."""
import argparse
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import time

from console_media import install_console
from package_guest import authenticate
from run import CACHE, ROOT, machine, wait_for


def fallback(guest, password, oom):
    sh = guest.shell
    failure = "MemoryMax=1M\nMemorySwapMax=0" if oom else "ExecStart=\nExecStart=/bin/false"
    sh("""set -e
sudo systemctl daemon-reload
sudo systemd-analyze verify bcon@tty2.service bcon-recovery@tty2.service
sudo chvt 2
sudo systemctl start bcon@tty2
sleep 2
sudo systemctl stop bcon@tty2
test "$(systemctl is-active getty@tty2)" = inactive
sudo systemctl reset-failed bcon@tty2 2>/dev/null || true
sudo mkdir -p /run/systemd/system/bcon@tty2.service.d
sudo tee /run/systemd/system/bcon@tty2.service.d/test.conf
sudo systemctl daemon-reload
sudo systemctl start bcon@tty2""", f"[Service]\n{failure}\n".encode())
    time.sleep(3)
    assert sh("systemctl is-active getty@tty2 || true").strip() == "inactive"
    wait_for("getty fallback", lambda: sh("systemctl is-active getty@tty2 || true").strip() == "active")
    sh("systemctl is-failed --quiet bcon@tty2")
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

    start = time.monotonic()
    print("cycle elapsed_s rss_kib threads fds zombies pts_sessions restarts", flush=True)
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
        print(i+1, round(time.monotonic()-start, 2), *sample, flush=True)
        assert len(sample) == 6 and sample[-3:] == ["0"] * 3, sample
        time.sleep(max(0, start+(i+1)*interval-time.monotonic()))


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
        time.sleep(2)
        guest.keys(" ".join(user) + " ret")
        time.sleep(1)
        guest.keys(" ".join(password) + " ret")
        time.sleep(4)
        guest.frame(service + "-" + name)
        shell = sh(f"pgrep -u {user} -x bash || true").strip()
        assert bool(shell) == (name in ("valid", "missing")), (name, shell)
        if shell:
            assert "seat0" in sh(f"loginctl list-sessions | grep -w {user}")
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
        subprocess.run(["cargo", "build", "--locked", "--target-dir", "target"], cwd=tree, check=True)
        subprocess.run(["strip", "target/debug/bcon"], cwd=tree, check=True)
        return (tree / "target/debug/bcon").read_bytes()


def rootless(guest, password, case):
    sh = guest.shell
    sh(r"""set -e
cat >.bash_profile <<'EOF'
[[ $- == *i* ]] || return
if [[ $(tty) == /dev/tty2 ]]; then
    export SHELL=/bin/bash RUST_LOG=info
    exec /usr/local/bin/bcon 2>bcon.log
fi
printf '\033[?25l\033[48;2;20;170;80m\033[2J\033[HSTATIC 日本語 😀'
while IFS= read -rsn1 k; do printf %s "$k" >>keys; printf '\033[HSTATIC'; done
EOF
cp .bash_profile .bashrc
sudo systemctl restart getty@tty2
sudo chvt 2""")
    time.sleep(2)
    authenticate(guest, password)
    guest.expect("before", lambda im: im.getpixel((200, 200)) == (20, 170, 80))
    pid = int(sh("pgrep -u tester -x bcon"))
    shell = sh(f"pgrep -P {pid} -x bash")
    guest.key("a")
    wait_for("original input", lambda: sh("cat keys 2>/dev/null || true") == "a", 5)
    if case == "gpu":
        time.sleep(.5)
        before = guest.frame("original")
        sh("touch block fault")
        guest.key("b")
        wait_for("failed recreate", lambda: "delaying test context" in sh("tail bcon.log"), 8)
        guest.key("x")  # A blind keystroke must not reach the shell.
        sh("rm block")
        wait_for("EGL recovery", lambda: "Restored EGL context" in sh("tail -50 bcon.log"), 8)
        guest.expect("repainted", lambda im: im.tobytes() == before.tobytes())
        sh("sudo chvt 3; sleep .7; sudo chvt 2")
        guest.expect("restored", lambda im: im.tobytes() == before.tobytes())
        assert sh(f"pgrep -P {pid} -x bash") == shell
        guest.key("d")
        wait_for("post-recovery input", lambda: sh("cat keys") == "abd", 5)
    elif case == "logind":
        sh("sudo systemctl restart systemd-logind")
        wait_for("return to getty", lambda: not sh(f"ps -p {pid} -o pid= || true").strip(), 10)
        assert "Seat control lost" in sh("cat bcon.log")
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


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("case", choices=["fallback", "oom", "soak", "auth", "shared-auth", "getty", "logind", "limits", "gpu"])
    parser.add_argument("--cycles", type=int, default=3)
    parser.add_argument("--interval", type=float, default=0)
    args = parser.parse_args()
    if args.cycles < 1 or args.interval < 0:
        parser.error("choose positive cycles and a nonnegative interval")
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", ROOT / "target"],
                   cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="console-recovery-", dir=CACHE))
    print(folder, flush=True)
    fault = build_fault_binary() if args.case == "gpu" else None
    with machine(folder, bochs=True, display=(1280, 800)) as guest:
        assert guest.qmp("query-kvm")["enabled"], "requires KVM"
        password, _ = install_console(guest, args.case in ("soak", "shared-auth"), "release")
        if args.case in ("auth", "getty", "shared-auth"):
            authenticate_cases(guest, ("getty" if args.case == "getty" else "bcon") + "@tty2")
        elif args.case in ("logind", "limits", "gpu"):
            if fault:
                guest.shell("sudo install -m755 /dev/stdin /usr/local/bin/bcon", fault)
            rootless(guest, password, args.case)
        elif args.case == "soak":
            soak(guest, password, args.cycles, args.interval)
        else:
            fallback(guest, password, args.case == "oom")


if __name__ == "__main__":
    main()
