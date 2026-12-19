"""KVM hardware cursor ioctl timing. Does not measure physical scanout."""
from pathlib import Path
import shutil
import subprocess
import tempfile

from run import CACHE, ROOT, machine


def build():
    # The guest generates only relative motion. Capture the last input event
    # of each batch and the instant the cursor ioctl successfully returns.
    with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
        tree = Path(tmp)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copyfile(ROOT / name, tree / name)
        shutil.copytree(ROOT / "src", tree / "src")
        with (tree / "src/main.rs").open("a") as f:
            f.write("\nstatic MOTION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);\n")
        replacements = [
            ("input/evdev.rs", "Event::Pointer(ptr_event) => {",
             "Event::Pointer(ptr_event) => { crate::MOTION.store(ptr_event.time_usec(), std::sync::atomic::Ordering::Relaxed);"),
            ("drm/cursor.rs", "&& hw.move_to(x, y) { return true; }",
             '&& hw.move_to(x, y) { eprintln!("MOTION {} {}", crate::MOTION.load(std::sync::atomic::Ordering::Relaxed), '
             'crate::latency::monotonic_usec().unwrap()); return true; }'),
        ]
        for name, needle, replacement in replacements:
            path = tree / "src" / name
            source = path.read_text()
            assert source.count(needle) == 1, name
            path.write_text(source.replace(needle, replacement))
        target = CACHE / "pointer-target"
        subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", target],
                       cwd=tree, check=True)
        return (target / "release/bcon").read_bytes()


WORKER = """#!/usr/bin/python3
import os
from pathlib import Path
import time

print('ready', flush=True)
Path('ready').touch()
while True:
    if not Path('load').exists():
        time.sleep(.01)
        continue
    load = Path('load').read_text()
    text = '日本語あいうえお端末表示'*4 if load == 'jp' else 'abcdefghijklmnopqrstuvwxyz'*4
    data = (text + '\\n').encode()*16
    for _ in range(40):
        os.write(1, data)
    with open("counts", "a") as f:
        print(load, int(time.monotonic()*1e6), 640, file=f)
"""


def distribution(values):
    values.sort()
    return " ".join(f"{values[int((len(values)-1)*p)]/1000:.3f}" for p in (.5, .95, .99, 1))


def summarize(output):
    lines = output.splitlines()
    print("load rows updates | event age ms p50 p95 p99 max | interval ms p50 p95 p99 max")
    for load in ("idle", "scroll", "jp"):
        start, end = map(int, next(s for s in lines if s.startswith(load + " ")).split()[1:])
        samples = [(int(x), int(y)) for line in lines if line.startswith("MOTION ")
                   for x, y in [line.split()[1:]] if start <= int(x) < end]
        assert len(samples) > 1, "no hardware cursor updates"
        rows = sum(640 for line in lines if line.startswith("COUNT" + load + " ")
                   and start <= int(line.split()[1]) < end)
        assert rows or load == "idle"
        age = distribution([y-x for x, y in samples])
        gaps = distribution([b[1]-a[1] for a, b in zip(samples, samples[1:])])
        print(load, rows, len(samples), "|", age, "|", gaps, flush=True)

    for label in ("edge", "return"):
        start, end = map(int, next(s for s in lines if s.startswith(label + " ")).split()[1:])
        updates = sum(start <= int(line.split()[1]) < end for line in lines if line.startswith("MOTION "))
        print(label, "cursor moves", updates, flush=True)
        if label == "edge":
            assert updates == 0, "motion against the edge moved the cursor"
        else:
            assert updates > 0, "cursor stayed pinned after reversing direction"


def main():
    binary = build()
    folder = Path(tempfile.mkdtemp(prefix="pointer-", dir=CACHE))
    print(folder, flush=True)
    with machine(folder) as guest:
        assert guest.qmp("query-kvm")["enabled"]
        sh = guest.shell
        sh("sudo modprobe uinput && cat >bench && chmod +x bench", WORKER.encode())
        sh("cat >mouse", Path(__file__).with_name("seat_buttons.py").read_bytes())
        sh("cat >bcon && chmod +x bcon", binary)
        sh(r"""set -e
cat >.bash_profile <<'END'
if [[ $(tty) == /dev/tty2 ]]; then
    export SHELL=$HOME/bench LIBSEAT_BACKEND=logind
    exec ./bcon --backend=seatd 2>bcon.log
fi
END
sudo mkdir -p /run/systemd/system/getty@tty2.service.d
printf '[Service]\nExecStart=\nExecStart=-/sbin/agetty --autologin tester --noclear %%I linux\nRestart=no\n' | sudo tee /run/systemd/system/getty@tty2.service.d/test.conf
sudo systemctl daemon-reload
sudo chvt 2
sudo systemctl restart getty@tty2
timeout 10 sh -c 'until test -e ready; do sleep .1; done'""")
        output = sh("sudo python3 mouse motion && grep '^MOTION' bcon.log && sed s/^/COUNT/ counts")
        (folder / "motion.txt").write_text(output)
        summarize(output)


if __name__ == "__main__":
    main()
