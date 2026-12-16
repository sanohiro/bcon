"""Alternate two release binaries on the same disposable KVM seat."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import tempfile
import time

from compare import color_mask
from gui import GUI, prepare
from run import CACHE, HERE, machine


def upload(g, directory, args):
    (directory / "comparison").write_text("bcon")
    subprocess.run(["cc", "-O2", HERE / "startup-launch.c", "-o",
                    directory / "startup-launch"], check=True)
    hashes = {}
    for name in ("before", "after"):
        binary = directory / name
        shutil.copy(getattr(args, name), binary)
        hashes[name] = hashlib.sha256(binary.read_bytes()).hexdigest()
    (directory / "builds.json").write_text(json.dumps(hashes, indent=2))
    archive = subprocess.check_output([
        "tar", "cf", "-", "-C", HERE, "start.sh", "worker.py", "scenarios.py",
        "playback.py", "compare_worker.py", "desktop.sh", "-C", CACHE, "mono.ttf",
        "-C", directory, "comparison", "startup-launch", "before", "after",
    ])
    g.shell("tar --warning=no-timestamp -xf - && chmod +x compare_worker.py before after "
            "&& touch colors.png reverse.png bcon " + ("virgl" if args.virgl else "") +
            (" startup-echo" if args.echo_delay_ms is not None else "") +
            " && bash start.sh", archive)


def validate_frame(stages):
    if not {"submitted", "retired"} <= stages.keys():
        raise RuntimeError("no completed frame")
    if "modeset_deferred" not in stages:
        return  # Older builds and the neutral startup path.
    # A recovery modeset has different timing boundaries. Keep its logs
    # for diagnosis and exclude it from the normal startup comparison.
    order = ("modeset_deferred", "frame_start", "rendered", "swap", "lock",
             "initial_commit_start", "modeset", "submitted", "retired")
    if ("initial_swap" in stages or "flip_event" in stages or
            not set(order).issubset(stages) or
            any(stages[a] > stages[b] for a, b in zip(order, order[1:]))):
        raise RuntimeError("unexpected initial modeset sequence")


def sample(g, directory, args, index, binary, trace, ticks):
    def marker():
        frame = g.frame()
        if color_mask(frame, (53, 184, 104)).histogram()[255] >= 1000:
            return frame
        return None

    g.shell("timeout 20 sh -c 'until test -f waiting; do sleep .01; done'")
    if args.cache == "cold" and index:
        # Run only inside this disposable overlay, never on the host.
        g.shell("sync && echo 3 | sudo tee /proc/sys/vm/drop_caches >/dev/null")
    cache = "cache" if args.cache == "warm" else f"cache-{index}-{binary}"
    if marker() is not None:
        raise RuntimeError("old worker marker still visible")
    start = time.perf_counter()
    g.shell(f"echo {binary} {cache} {trace} >launch.fifo")
    while (frame := marker()) is None:
        if time.perf_counter() - start > 10:
            raise TimeoutError(g.shell("tail run.log; tail bcon.log"))
        time.sleep(.002)
    elapsed = round(1000 * (time.perf_counter() - start), 3)
    echo = {}
    if args.echo_delay_ms is not None:
        if args.echo_delay_ms:
            time.sleep(args.echo_delay_ms / 1000)
        sent = time.perf_counter()
        g.qmp("send-key", keys=[{"type": "qcode", "data": "x"}], **{"hold-time": 30})
        while color_mask(g.frame(), (201, 96, 51)).histogram()[255] < 1000:
            if time.perf_counter() - sent > 5:
                raise TimeoutError("missing first key echo")
        end = time.perf_counter()
        echo = dict(echo_delay_ms=args.echo_delay_ms, echo_ms=round(1000 * (end - sent), 3),
                    launch_to_echo_ms=round(1000 * (end - start), 3))
    # Inspect the actual worker text alongside the marker after stopping the clock.
    if not index:
        frame.save(directory / f"{binary}.png")
    time.sleep(.15)
    log = g.shell('set -e; pid=$(cat terminal.pid); cat /proc/$pid/stat launch.ns info.json; '
                  'echo; grep ^Rss: /proc/$pid/smaps_rollup; cat run.log; kill -TERM "$pid"')
    (directory / f"{index}-{binary}.log").write_text(log)
    stat, epoch, info, rss, rest = log.split("\n", 4)
    renderer = next(line for line in rest.splitlines() if "Renderer:" in line)
    if ("virgl" if args.virgl else "llvmpipe") not in renderer.lower() or (
            args.virgl and any(s in renderer.lower() for s in ("llvmpipe", "softpipe", "swrast"))):
        raise RuntimeError(renderer)
    fields = stat.split()
    result = dict(round=index, binary=binary, cache=args.cache, renderer=renderer,
                  tablet="virtio" if args.virtio_tablet else "usb",
                  visible_ms=elapsed, rss_kib=int(rss.split()[1]),
                  cpu_ms=1000 * (int(fields[13]) + int(fields[14])) / ticks,
                  minor=int(fields[9]), major=int(fields[11]), **json.loads(info), **echo)
    if trace:
        stages = {k: int(t) for k, t in re.findall(r"^BCON_STARTUP_US (\w+) (\d+)$", rest, re.M)}
        validate_frame(stages)
        result["startup_us"] = stages
        entry = re.search(r"^BCON_MAIN_MONOTONIC_US (\d+)$", rest, re.M)
        if entry:
            result["exec_to_main_us"] = int(entry[1]) - int(epoch) // 1000
    return result


def summarize(samples):
    """Compare paired rounds in launch order within each binary."""
    before, after = samples["before"], samples["after"]
    if not before or len(before) != len(after):
        raise ValueError("expected complete startup pairs")
    result = {"pairs": len(before), "wins": sum(b > a for b, a in zip(before, after))}
    for name, values in samples.items():
        if len(values) == 1:
            low = median = high = values[0]
        else:
            low, median, high = statistics.quantiles(values, method="inclusive")
        result[name] = dict(q1_ms=low, median_ms=median, q3_ms=high)
    result["reduction_percent"] = 100 * (1 - result["after"]["median_ms"] /
                                         result["before"]["median_ms"])
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--repeat", type=int, default=10)
    parser.add_argument("--cache", choices=("cold", "shader", "warm"), default="warm")
    parser.add_argument("--virgl", action="store_true")
    parser.add_argument("--virtio-tablet", action="store_true",
                        help="replace USB tablet with virtio for input diagnostics")
    parser.add_argument("--echo-delay-ms", type=int,
                        help="send x this many ms after seeing the marker and time its echo")
    args = parser.parse_args()
    if args.echo_delay_ms is not None and args.echo_delay_ms < 0:
        parser.error("--echo-delay-ms must be nonnegative")
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    prepare()
    directory = Path(tempfile.mkdtemp(prefix="startup-", dir=CACHE))
    print(directory, flush=True)
    trace = int(os.getenv("BCON_STARTUP_TIMING") == "1")
    samples = {"before": [], "after": []}
    with machine(directory, base=GUI, virgl=args.virgl, virtio_tablet=args.virtio_tablet) as g:
        if not g.qmp("query-kvm")["enabled"]:
            raise RuntimeError("startup comparisons require KVM")
        (directory / "input-devices.txt").write_text(g.shell("cat /proc/bus/input/devices"))
        ticks = int(g.shell("getconf CLK_TCK"))
        upload(g, directory, args)
        for index in range(args.repeat + 1):
            for name in (samples if index % 2 else reversed(samples)):
                row = sample(g, directory, args, index, name, trace, ticks)
                with (directory / "samples.jsonl").open("a") as output:
                    print(json.dumps(row), file=output)
                print(index, name, row["visible_ms"], flush=True)
                if index:
                    samples[name].append(row["visible_ms"])
    summary = json.dumps(summarize(samples), indent=2)
    (directory / "summary.json").write_text(summary + "\n")
    print(summary)


if __name__ == "__main__":
    main()
