"""Repeat real media interactions in one KVM console and sample bcon's memory."""
import argparse
import json
import subprocess
import tempfile
import time
from pathlib import Path

from compare import memory_kib
from run import CACHE, ROOT, Guest, check_flip_timeouts, machine


class MediaGuest(Guest):
    def sample(self, phase):
        self.health()
        sample = memory_kib(self, pid=self.pid)
        fds, peak = self.shell(
            f"set -e; cd /proc/{int(self.pid)}; ls fd | wc -l; awk '/^VmHWM:/ {{print $2}}' status"
        ).split()
        sample.update(phase=phase, fds=int(fds), peak_kib=int(peak),
                      elapsed_s=round(time.monotonic() - self.start, 3))
        with (self.artifacts / "memory.jsonl").open("a") as output:
            print(json.dumps(sample), file=output)
        print(phase, "RSS", sample["Rss"], "PSS", sample["Pss"], "KiB, FDs", fds, flush=True)

    def interactive(self, name):
        super().interactive(name)
        self.sample(f"{self.cycle}-{name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cycles", type=int, default=10)
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("expected a positive cycle count")
    subprocess.run(["cargo", "build", "--locked", "--release", "--target-dir", ROOT / "target"],
                   cwd=ROOT, check=True)
    folder = Path(tempfile.mkdtemp(prefix="media-soak-", dir=CACHE))
    print(folder, flush=True)
    with machine(folder, guest_cls=MediaGuest) as guest:
        if not guest.qmp("query-kvm")["enabled"]:
            raise RuntimeError("media soak requires KVM")
        guest.shell("sudo install -m755 /dev/stdin /usr/bin/bcon",
                    (ROOT / "target/release/bcon").read_bytes())
        guest.upload(installed=True)
        guest.start = time.monotonic()
        guest.sample("idle")
        for cycle in range(1, args.cycles + 1):
            guest.cycle = cycle
            for name in ("video", "mpv", "casty"):
                guest.shell(f"rm -f {name}.ready {name}.done")
                guest.case(name)
                guest.sample(f"{cycle}-{name}-exit")
        time.sleep(5)
        guest.sample("rest")
    check_flip_timeouts(folder / "bcon.log")


if __name__ == "__main__":
    main()
