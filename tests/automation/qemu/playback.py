"""Numbered YUV frames and display-side sampling of mpv's Kitty output."""

from array import array
import math
import statistics
import time

RATES = {"play30": 30, "play60": 60, "small60": 60, "shm30": 30, "shm60": 60, "opostoff60": 60}
HD = {"hd60": (1280, 720), "fullhd60": (1920, 1080)}
HD.update({"shm" + name: size for name, size in HD.items()})
SHARED = {"shm30", "shm60", "shmhd60", "shmfullhd60"}
RATES.update(dict.fromkeys((*HD, "av60", "hda60"), 60))
SECONDS = 4


def clip(path, fps, width=640, height=360):
    # The central stripe encodes an 8-bit number and its complement.
    # A moving bar above and below it makes motion easy to inspect.
    with path.open("wb") as out:
        out.write(f"YUV4MPEG2 W{width} H{height} F{fps}:1 Ip A1:1 C420jpeg\n".encode())
        for n in range(-fps // 2, SECONDS * fps + fps // 2):
            index = n if 0 <= n < SECONDS * fps else 255
            bits = f"10{index:08b}{255-index:08b}01"
            line = b"".join(bytes([235 if bit == "1" else 16]) * (width // 20) for bit in bits)
            pos = (n * 7) % (width - 40)
            motion = bytes([60]) * pos + bytes([200]) * 40 + bytes([100]) * (width - 40 - pos)
            out.write(b"FRAME\n" + motion * (height // 3) + line * (height // 3) + motion * (height // 3))
            out.write(bytes([128]) * (width * height // 2))


def decode(frame):
    return decode_rows(frame.height, lambda y: frame.crop((0, y, frame.width, y + 1)))


def decode_rows(height, row):
    for y in (height // 2, 360, 180, 260, 420):
        stripe = row(y).convert("L")
        bounds = stripe.point([0] * 192 + [255] * 64).getbbox()
        if not bounds or bounds[2] - bounds[0] < 300:
            continue
        left, _, right, _ = bounds
        bits = "".join("1" if stripe.getpixel((left + (2*i+1)*(right-left)//40, 0)) > 150
                       else "0" for i in range(20))
        if bits.startswith("10") and bits.endswith("01"):
            index = int(bits[2:10], 2)
            if index + int(bits[10:18], 2) == 255:
                return index, right - left
    return None


def sample_ppm(path):
    """Read only the counter rows and the ready marker on QEMU's raw PPM path."""
    from PIL import Image

    with path.open("rb") as stream:
        if stream.readline() == b"P6\n":
            dims = stream.readline().split()
            if len(dims) == 2 and all(d.isdigit() for d in dims) and stream.readline() == b"255\n":
                width, height = map(int, dims)
                start = stream.tell()

                def row(y):
                    stream.seek(start + y * width * 3)
                    return Image.frombytes("RGB", (width, 1), stream.read(width * 3))

                reading = decode_rows(height, row)
                return reading, reading is None and row(15).getpixel((45, 0)) == (53, 184, 104)
    with Image.open(path) as frame:
        return decode(frame), frame.getpixel((45, 15)) == (53, 184, 104)


# Allow up to three 60 Hz frames for guest audio and host WAV buffering.
MAX_AV_OFFSET_MS = 50


def detect_pulses(channels, chunk, count, elapsed):
    """Record rising pulses independently for each channel of stereo PCM."""
    samples = array("h", chunk)
    for i in range(0, len(samples), 2):
        for channel, pulses in enumerate(channels):
            if abs(samples[i + channel]) >= 4096 and (not pulses or count - pulses[-1][0] > 2400):
                ms = elapsed * 1000 - (len(samples) - i) / 96
                pulses.append((count, round(ms, 2)))
        count += 1
    return count


def valid_audio(result):
    left = result["audio_pulses"]
    right = result["audio_pulses_right"]
    offsets = result["audio_minus_video_ms"]
    # Both channels carry identical PCM, so their leading samples must coincide.
    return (len(left) == len(right) == len(offsets) == SECONDS
            and all(a[0] == b[0] for a, b in zip(left, right))
            and all(abs(b[0] - a[0] - 48000) <= 480 for a, b in zip(left, left[1:]))
            and all(ms is not None and abs(ms) <= MAX_AV_OFFSET_MS for ms in offsets))


def audio_pulses(path, start, screenshot):
    """Observe QEMU's 48 kHz stereo WAV writes on the host monotonic clock."""
    channels = ([], [])
    pending = b""
    count = 0
    saved = False
    with path.open("rb") as stream:
        stream.seek(44)  # PCM header, finalized on VM shutdown.
        while (elapsed := (time.monotonic_ns() - start) / 1e9) < 6:
            if elapsed >= 3 and not saved:
                screenshot()
                saved = True
            chunk = pending + stream.read()
            # The recorder can still be writing the last stereo sample.
            end = len(chunk) // 4 * 4
            pending = chunk[end:]
            if end:
                count = detect_pulses(channels, chunk[:end], count, time.monotonic() - start / 1e9)
            time.sleep(0.002)
    return channels


def capture_swaps(g, name):
    """Read timestamped SDL swaps, independent of the host polling interval."""
    from PIL import Image

    width = g.display[0]
    y = {"small60": 180, "hda60": 180, "shmfullhd60": 576, "fullhd60": 576}.get(name, 360)
    rows = g.tmp / "frame.ppm.rows"
    tmp = rows.with_suffix(".new")
    tmp.write_bytes(f"{y}\n".encode())
    start = time.monotonic_ns()
    tmp.replace(rows)
    try:
        # Save an actual full frame from the middle of playback.
        if name == "hda60":
            pulses, right = audio_pulses(g.artifacts / "audio.wav", start, lambda: g.frame(name))
        else:
            time.sleep(3)
            g.frame(name)
        g.shell(f"timeout 25 sh -c 'until test -f {name}.done; do sleep .05; done'")
    finally:
        rows.replace(tmp)
    events = []
    swaps = []
    detected = None
    with tmp.open("rb") as stream:
        stream.readline()
        while len(record := stream.read(8 + width * 4)) == 8 + width * 4:
            elapsed = (int.from_bytes(record[:8], "little") - start) / 1e9
            swaps.append(elapsed)
            image = Image.frombytes("RGBA", (width, 1), record[8:])
            reading = decode_rows(1, lambda _: image)
            if reading:
                n, detected = reading
                if n < RATES[name] * SECONDS and (not events or events[-1][0] != n):
                    events.append((n, round(elapsed * 1000, 2)))
    result = metrics(name, events, swaps, detected, (time.monotonic_ns() - start) / 1e9)
    result.update(capture="SDL swap scanline", swaps=len(swaps))
    if name == "hda60":
        frames = dict(events)
        result["audio_pulses"] = pulses
        result["audio_pulses_right"] = right
        result["audio_minus_video_ms"] = [
            round(ms - frames[i * 60], 2) if i * 60 in frames else None
            for i, (_, ms) in enumerate(pulses)
        ]
    return result


def capture(g, name):
    from PIL import Image

    if g.virgl:
        return capture_swaps(g, name)
    start = time.perf_counter()
    events = []
    polls = []
    sample = None
    width = None
    fallback = None
    while True:
        path = g.screendump()
        elapsed = time.perf_counter() - start
        polls.append(elapsed)
        reading, ready = sample_ppm(path)
        if fallback is None and sample is None and elapsed > 2:
            with Image.open(path) as image:
                fallback = image.copy()
        if reading is not None:
            n, width = reading
            if n < RATES[name] * SECONDS and (not events or events[-1][0] != n):
                events.append((n, round(elapsed * 1000, 2)))
                if sample is None or n == RATES[name] * 2:
                    with Image.open(path) as image:
                        sample = image.copy()
        elif elapsed > 1 and ready:
            break
        if elapsed > 15:
            break
    (sample or fallback or g.frame()).save(g.artifacts / f"{name}.png")
    return metrics(name, events, polls, width, elapsed)


def complete_playback(name, result):
    """Require ordered presentation at the source cadence with no lost frames."""
    if name == "hda60" and not valid_audio(result):
        return False
    rate = RATES[name]
    events = result["frames"]
    if [n for n, _ in events] != list(range(rate * SECONDS)):
        return False
    duration = events[-1][1] - events[0][1]
    return (abs(duration - 1000 * (len(events) - 1) / rate) <= 2000 / rate
            and result["max_gap_ms"] <= 2000 / rate
            and result.get("kitty_errors", 0) == 0
            and result.get("mpv", {}).get("frame-drop-count") == 0
            and result.get("mpv", {}).get("decoder-frame-drop-count") == 0
            and result["status"] == 0)


def metrics(name, events, polls, width, elapsed):
    gaps = [b[1] - a[1] for a, b in zip(events, events[1:])]
    count = len({n for n, _ in events})
    scan_gaps = sorted(1000 * (b - a) for a, b in zip(polls, polls[1:]))
    return {
        "poll_max_ms": round(scan_gaps[-1], 2) if scan_gaps else None,
        "poll_p95_ms": round(scan_gaps[math.ceil(.95 * len(scan_gaps)) - 1], 2) if scan_gaps else None,
        "frames": events, "seen": count, "expected": RATES[name] * SECONDS,
        "width_px": width, "poll_hz": round(len(polls) / elapsed, 1),
        "p95_gap_ms": round(sorted(gaps)[math.ceil(.95 * len(gaps)) - 1], 2) if gaps else None,
        "max_gap_ms": round(max(gaps), 2) if gaps else None,
        "median_gap_ms": round(statistics.median(gaps), 2) if gaps else None,
    }
