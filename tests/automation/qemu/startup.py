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
    if "worker_draw" in stages:
        worker = ("renderers_ready", "worker_draw", "gpu_ready", "surface_start")
        if (not set(worker).issubset(stages) or
                any(stages[a] > stages[b] for a, b in zip(worker, worker[1:]))):
            raise RuntimeError("unexpected worker draw sequence")
    if "modeset_deferred" not in stages:
        return  # Older builds and the neutral startup path.
    # A recovery modeset has different timing boundaries. Keep its logs
    # for diagnosis and exclude it from the normal startup comparison.
    atomic = ("modeset_test_start", "modeset_commit_start", "modeset_commit_return")
    cursor = ("initial_cursor_start", "initial_cursor_created", "initial_cursor_done")
    # Legacy KMS has no atomic ioctls. Older builds lack both sets of markers.
    order = ["modeset_deferred", "frame_start", "rendered", "swap", "lock",
             "initial_commit_start"]
    if stages.keys() & set(atomic):
        order.extend(atomic)
    order.append("modeset")
    if stages.keys() & set(cursor):
        order.extend(cursor)
    order.extend(("submitted", "retired"))
    if ("initial_swap" in stages or "flip_event" in stages or
            not set(order).issubset(stages) or
            any(stages[a] > stages[b] for a, b in zip(order, order[1:]))):
        raise RuntimeError("unexpected initial modeset sequence")


def exec_to_pty_frame_us(exec_to_main_us, stages):
    """Only attribute first-frame retirement to PTY content seen before drawing."""
    if ("pty_change" in stages and "frame_start" in stages and
            stages["pty_change"] <= stages["frame_start"] <= stages["retired"]):
        return exec_to_main_us + stages["retired"]
    return None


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
        while color_mask(echo_frame := g.frame(), (201, 96, 51)).histogram()[255] < 1000:
            if time.perf_counter() - sent > 5:
                # The disposable guest and its input-device timings disappear
                # on teardown. Preserve the failed round just like a success.
                stem = directory / f"{index}-{binary}-missing-echo"
                echo_frame.save(stem.with_suffix(".png"))
                stem.with_suffix(".log").write_text(g.shell("cat run.log"))
                raise TimeoutError(f"missing first key echo in round {index} ({binary})")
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
            result["exec_to_pty_frame_us"] = exec_to_pty_frame_us(
                result["exec_to_main_us"], stages)
    return result


def summarize(samples, unit="ms"):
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
        result[name] = {f"q1_{unit}": low, f"median_{unit}": median, f"q3_{unit}": high}
        if unit == "ms":
            result[name]["under_100_ms"] = sum(t < 100 for t in values)
    baseline = result["before"][f"median_{unit}"]
    if baseline:
        result["reduction_percent"] = 100 * (1 - result["after"][f"median_{unit}"] / baseline)
    return result


def summarize_interval(rows, start, end):
    samples = {}
    for name, group in rows.items():
        samples[name] = []
        for row in group:
            marks = row.get("startup_us", {})
            if start not in marks or end not in marks or marks[end] < marks[start]:
                return None
            samples[name].append((marks[end] - marks[start]) / 1000)
    return summarize(samples)


def summarize_launches(rows, inventory=""):
    visible = {name: [r["visible_ms"] for r in group] for name, group in rows.items()}
    result = summarize(visible)
    for metric, unit in (("rss", "kib"), ("echo", "ms"), ("launch_to_echo", "ms")):
        key = f"{metric}_{unit}"
        if all(r.get(key) is not None for group in rows.values() for r in group):
            result[metric] = summarize(
                {name: [r[key] for r in group] for name, group in rows.items()}, unit)
    if any("startup_us" in r for group in rows.values() for r in group):
        for label, start, end in (
            ("seat_assignment", "libinput_assign", "libinput"),
            ("font_lookup", "fonts_start", "fallback_fonts"),
            ("keymap", "xkb_start", "xkb_ready"),
        ):
            interval = summarize_interval(rows, start, end)
            if interval is not None:
                result[label] = interval
        # event numbers are local to this boot, even for identical guest devices.
        result["device_open"] = {}
        for block in inventory.split("\n\n"):
            name = re.search(r'^N: Name="(.*)"$', block, re.M)
            event = re.search(r"^H: Handlers=.*?\b(event[0-9]+)\b", block, re.M)
            if name and event:
                node = event[1]
                interval = summarize_interval(rows, node + "_start", node + "_open")
                if interval is not None:
                    result["device_open"][node] = dict(name=name[1], **interval)
        frames = {name: [r["exec_to_pty_frame_us"] / 1000 for r in group
                         if r.get("exec_to_pty_frame_us") is not None]
                  for name, group in rows.items()}
        result["pty_frame_counts"] = {name: len(times) for name, times in frames.items()}
        # Dropping unmatched launches would bias the comparison and mispair rounds.
        if all(len(times) == result["pairs"] for times in frames.values()):
            result["exec_to_pty_frame"] = summarize(frames)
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
        inventory = g.shell("cat /proc/bus/input/devices")
        (directory / "input-devices.txt").write_text(inventory)
        ticks = int(g.shell("getconf CLK_TCK"))
        upload(g, directory, args)
        for index in range(args.repeat + 1):
            for name in (samples if index % 2 else reversed(samples)):
                row = sample(g, directory, args, index, name, trace, ticks)
                with (directory / "samples.jsonl").open("a") as output:
                    print(json.dumps(row), file=output)
                print(index, name, row["visible_ms"], flush=True)
                if index:
                    samples[name].append(row)
    summary = json.dumps(summarize_launches(samples, inventory), indent=2)
    (directory / "summary.json").write_text(summary + "\n")
    print(summary)


if __name__ == "__main__":
    main()
