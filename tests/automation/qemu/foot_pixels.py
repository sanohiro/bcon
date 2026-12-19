"""Check Sixel overwrites and DECSTBM scrolling in two disposable VTs."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

CSI = "\033["
RESET = CSI + "r" + CSI + "0m" + CSI + "2J" + CSI + "H"
STAGES = ("sixel", "write", "erase", "region", "up", "up-full", "down", "down-full")


def worker():
    """Run under compare_worker.raw in the foreground guest terminal."""
    image = "\033P0;0;0q\"1;1;100;60#1;2;100;0;0#1" + "-".join(["!100~"] * 10) + "\033\\"

    def screen(rows):
        return RESET + "".join(
            f"{CSI}{row};1H{CSI}48;2;17;{line * 11};151m{line:02} 日本語 -> {'.' * 40}{CSI}0m"
            for row, line in enumerate(rows, 1) if line
        )

    original = list(range(1, 17))
    up = original[:2] + original[3:14] + [0] + original[14:]
    down = up[:2] + [0] + up[2:13] + up[14:]
    sequences = (
        RESET + image,
        CSI + "2;4HX",
        RESET + image + CSI + "2;4H" + CSI + "X",
        screen(original),
        CSI + "3;14r" + CSI + "S",
        screen(up),
        CSI + "3;14r" + CSI + "T",
        screen(down),
    )
    try:
        for stage, seq in zip(STAGES, sequences, strict=True):
            os.write(1, (CSI + "?25l" + seq).encode())
            Path("pixel-ready").write_text(stage)
            if os.read(0, 1) != b"\r":
                raise RuntimeError(stage)
    finally:
        os.write(1, (RESET + CSI + "?25h").encode())
    return True


def capture(directory, term):
    import compare
    path = directory / term
    path.mkdir()
    result = {}
    base = compare.EXTRA_GUI if term == "foot" else compare.GUI
    with compare.machine(path, base=base, display=(1024, 768)) as g:
        x, y, w, h = compare.upload(g, term, result, False)
        result["layout"] = [x, y, w, h]
        result["version"] = g.shell((compare.foot_command() if term == "foot" else "./bcon") + " --version").strip()
        g.shell("cat >vt_audit.py", Path(__file__).read_bytes())
        compare.command(g, "vt-audit")
        frames = {}
        for stage in STAGES:
            g.shell(f"timeout 8 sh -c 'until grep -Fxq {stage} pixel-ready 2>/dev/null; do sleep .02; done'")
            time.sleep(.25)
            frame = g.frame(stage)
            if stage in ("sixel", "write", "erase"):
                area = frame.crop((x, y, x + 100, y + 60))
                result[stage] = compare.color_mask(area, (255, 0, 0)).histogram()[255]
            else:
                frames[stage] = frame.crop((x, y, x + 60 * w, y + 16 * h)).tobytes()
            g.key("ret")
        compare.finish(g, "vt-audit")
        for direction in ("up", "down"):
            result[direction] = (frames[direction] != frames["region"]
                                 and frames[direction] == frames[direction + "-full"])
        if result["sixel"] != 6000:
            raise RuntimeError(f"unexpected baseline: {result}")
    return result


if __name__ == "__main__":
    import compare
    compare.prepare()
    compare.prepare_extra()
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", "target"],
                   cwd=compare.ROOT, check=True)
    directory = Path(tempfile.mkdtemp(prefix="foot-pixels-", dir=compare.CACHE))
    print(directory, flush=True)
    result = {term: capture(directory, term) for term in ("bcon", "foot")}
    print(json.dumps(result, indent=2))
    (directory / "result.json").write_text(json.dumps(result, indent=2) + "\n")
