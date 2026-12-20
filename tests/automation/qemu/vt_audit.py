"""Probe a disposable terminal over its foreground PTY. All coordinates are one-based."""
import argparse
import json
import os
from pathlib import Path
import re
import select
import subprocess
import tempfile
import termios
import time
import tty

ESC = "\033"
CSI = ESC + "["
ST = ESC + "\\"
RESET = CSI + "?1047l\033[?1049l\033(B\033[0m\033[?6l\033[?7h\033[?45l\033[?69l\033[r\033[2J\033[H"
FLAGS = (0, 1, 3, 8, 11, 31)
KEYS = ("ctrl+a", "shift+3", "ctrl+shift+2", "ctrl+shift+slash", "ctrl+shift+a", "alt+b", "shift+tab", "f3",
        "ctrl+up", "kp_enter", "meta_r+a", "ret")


def samples(width):
    edge = "x" * width
    for name, tail in {
        "save": "\0337\033[H\0338", "1049": "\033[?1049h\033[?1049l",
        "el": "\033[K", "el1": "\033[1K", "el2": "\033[2K",
        "ed": "\033[J", "ed1": "\033[1J", "ed2": "\033[2J",
        "ech": "\033[X", "dch": "\033[P", "ich": "\033[@", "bs": "\b",
        "tab": "\t", "sgr": "\033[1m", "dsr": "\033[5n",
        "combining": "\u0301", "scosc": "\033[s\033[H\033[u",
    }.items():
        yield "edge/" + name, edge + tail + "a"
    for name, text in {"wide": "日", "heart": "❤️", "watch": "⌚︎", "keycap": "1️⃣",
                       "flag": "🇯🇵", "combining": "が"}.items():
        yield "last/" + name, edge[:-1] + text + "x"
    for name, sequence in {
        "1049-enter": "\033[3;4H\033[?1049h",
        "1047-enter": "\033[3;4H\033[?1047h",
        "alt-slot": "\033[?1049h\033[3;4H\0337\033[?1049l\033[?1049h\0338",
        "scosc": "\033[2;3H\033[s\033[4;5H\033[u",
        "decaln": "\033[2;4H\033#8", "deccolm": "\033[2;4H\033[?3h",
        "reverse-wrap": "\033[?45h\033[2;1H\b",
        "wrapped-bs": "\033[?45h" + edge + "a\b\b",
        "reverse-index": "\033[4;4H\033M", "repeat": "日\033[3b",
        "tab-forward": "\033[2I", "tab-back": "\033[2;25H\033[2Z",
        "origin": "\033[4;9r\033[?6h\033[2;5H", "origin-vpa": "\033[4;9r\033[?6h\033[3d",
        "above": "\033[4;9r\033[2;5H\033[99B", "below": "\033[4;9r\033[12;5H\033[99A",
        "lr-home": "\033[?69h\033[3;10s\033[?6h",
        "lr-wrap": "\033[?69h\033[3;10s\033[1;9Habc",
        "lr-tab": "\033[?69h\033[3;10s\033[1;9H\t",
    }.items():
        yield "cursor/" + name, sequence
    for text in ("A", "日本語", "か\u3099", "ｶﾞ", " \u0361", "\u0301A", "👩‍💻", "👩🏾‍🚀",
                 "🇯🇵", "🇯🇵🇺🇸", "1️⃣", "1⃣", "☀️", "⌚︎", "🙂︎", "❤︎", "❤️", "🏳️‍🌈",
                 "👨‍👩‍👧‍👦", "🫨", "क्ष", "한글", "한", "a\u200db", "✈️", "🏃‍➡️"):
        yield "text/" + text, text


def requests():
    for mode in (1, 3, 5, 6, 7, 12, 25, 40, 45, 47, 66, 67, 69, 80, 1000, 1002, 1003, 1004,
                 1005, 1006, 1007, 1015, 1016, 1047, 1048, 1049, 2004, 2026, 2027, 2031, 2048):
        yield f"mode/{mode}", f"\033[?{mode}$p"
    # The malformed keyboard sequence is a negative control. Neither terminal replied.
    for name, query in {"da1": "c", "da2": ">c", "da3": "=c", "version": ">q",
                        "size": "18t", "pixels": "14t", "cell": "16t", "kitty": "?u",
                        "keyboard": ">4;?m", "theme": "?996n", "cpr": "?6n"}.items():
        yield "query/" + name, CSI + query
    for item in ("m", "r", "s", " q", '"q', '"p'):
        yield "rqss/" + item, "\033P$q" + item + ST
    for item in ("TN", "RGB", "Co", "Tc", "Smulx", "Setulc", "Ss", "Se", "Ms", "Su", "Sync"):
        yield "cap/" + item, "\033P+q" + item.encode().hex() + ST
    for item in ("4;1", "10", "11", "12"):
        yield "color/" + item, "\033]" + item + ";?" + ST


def receive(suffix):
    end = time.monotonic() + 1
    data = bytearray()
    while not data.endswith(suffix):
        if not select.select([0], [], [], max(0, end - time.monotonic()))[0]:
            raise TimeoutError(f"missing PTY fence after {data!r}")
        data.extend(os.read(0, 4096))
    return bytes(data[:-len(suffix)]).decode()


def probe():
    width, height = os.get_terminal_size()
    if width < 30 or height < 12:
        raise ValueError("Use at least 30 columns and 12 rows")
    result = {"size": [width, height]}
    for name, text in samples(width):
        os.write(1, (RESET + text + CSI + "6n").encode())
        row, col = receive(b"R").rsplit(CSI, 1)[1].split(";")
        result[name] = [int(row), "right" if int(col) == width else int(col)]
    os.write(1, RESET.encode())
    for name, text in requests():
        os.write(1, (text + CSI + "5n").encode())
        result[name] = receive(b"\033[0n")
    # Change one mode at a time after observing all unmodified replies.
    for mode in (45, 66, 67, 69, 1007, 2027, 2031, 2048):
        restore = "h" if result[f"mode/{mode}"].endswith(";1$y") else "l"
        os.write(1, f"\033[?{mode}h\033[?{mode}$p\033[5n".encode())
        result[f"enabled/{mode}"] = receive(b"\033[0n")
        os.write(1, f"\033[?{mode}{restore}\033[5n".encode())
        receive(b"\033[0n")
    return result


def kitty_extensions():
    """Exercise replies and cursor effects without reading clipboard or user data."""
    for name, command in {
        "rgb": "a=q,i=31,s=1,v=1,f=24;AAAA",
        "place": "a=q,i=32,e=T,U=1,C=1,z=-1",
        "frame": "a=q,i=33,e=f,r=1,X=1",
        "compose": "a=q,i=34,e=c,C=1",
        "indexed": "a=q,i=35,e=T,f=8,N=1",
        "delete": "a=q,i=36,e=d,d=R",
        "relative": "a=q,i=37,e=p,P=1,Q=2,H=-1,V=1",
        "quiet": "a=q,i=38,s=1,v=1,f=24,q=2;AAAA",
        "upload": "a=t,i=39,s=1,v=1,f=24;AAAA",
        "show": "a=p,i=39,p=2,C=1",
        "remove": "a=d,d=I,i=39",
        "removed": "a=p,i=39",
    }.items():
        yield name, ESC + "_G" + command + ST
    for name, data in {
        "colors": "21;foreground=?;background=?;cursor=?;1=?",
        "pointer": "22;?__current__", "pointer-shapes": "22;?pointer,wait",
        "size": "66;w=3;abc", "scale": "66;s=2;A",
        "narrow": "66;w=1;日", "wide": "66;w=2;A",
        "fraction": "66;n=1:d=2:w=1;ab",
    }.items():
        yield name, CSI + "H" + ESC + "]" + data + ST + CSI + "6n"
    yield "cursors", CSI + "> q"
    for name in ("name", "version", "allow_hyperlinks", "font_size", "background", "foreground"):
        yield name, ESC + "P+q" + ("kitty-query-" + name).encode().hex() + ST
    for mode in (1, 2, 3, 4, 5):
        yield f"underline-{mode}", f"{CSI}4:{mode}m{ESC}P$qm{ST}{CSI}0m"
    yield "stack", (ESC + "]30001" + ST + ESC + "]11;#abcdef" + ST +
                    ESC + "]30101" + ST + ESC + "]11;?" + ST + ESC + "]111" + ST)


# Exercise the mode with physical input. Fence only after a complete notch.
FOOT_INPUT = {
    "keypad-normal": ("?66l", "kp_1"),
    "keypad-app": ("?66h", "kp_1"),
    "wheel-off": ("?1049h\033[?1007l", "wheel-up"),
    "wheel-on": ("?1049h\033[?1007h", "wheel-up"),
    "wheel-cursor": ("?1049h\033[?1007h\033[?1h", "wheel-down"),
    "wheel-sgr": ("?1049h\033[?1007h\033[?1000h\033[?1006h", "wheel-up"),
}


def foot_extensions():
    """Probe negotiated behavior separately from the common terminal baseline."""
    for mode in (1034, 1035, 1036, 1042, 1070, 2033, 8452, 737769):
        yield f"mode-{mode}", f"{CSI}?{mode}$p"
    yield "visibility", CSI + "?998n"
    yield "subscribe", CSI + "?2033h" + CSI + "?2033$p" + CSI + "?2033l"
    for mode in (66, 1007, 2027):
        yield f"toggle-{mode}", "".join(
            f"{CSI}?{mode}{op}{CSI}?{mode}$p" for op in "slhr")
    for slot in (17, 19):
        for name, spec in (("query", "?"), ("set", "#123456"), ("reset", None)):
            osc = ESC + "]"
            change = "" if spec == "?" else osc + (str(slot + 100) if spec is None
                                                    else f"{slot};{spec}") + ST
            yield f"{slot}-{name}", change + osc + f"{slot};?" + ST
    for name, data in (("ascii", "w=2;A"), ("cjk", "w=1;日"), ("multi", "w=3;abc"),
                       ("emoji", "w=1;👩‍💻"), ("scale", "s=2;A")):
        yield "width-" + name, CSI + "H" + ESC + "]66;" + data + ST + CSI + "6n"
    for item in ("pointer", "text", "wait"):
        osc = ESC + "]22;"
        yield item, osc + item + ST + osc + "?__current__" + ST + osc + ST


def worker():
    result = probe()
    for group, extensions in (("kitty", kitty_extensions), ("foot", foot_extensions)):
        if not Path("audit-" + group).exists():
            continue
        for name, seq in extensions():
            os.write(1, (seq + CSI + "5n").encode())
            result[group + "/" + name] = receive(b"\033[0n")
        os.write(1, RESET.encode())
    if Path("audit-foot").exists():
        for name, (mode, _) in FOOT_INPUT.items():
            os.write(1, (CSI + mode + CSI + "5n").encode())
            receive(b"\033[0n")
            Path("audit-ready").write_text(name)
            result["foot/" + name] = receive(b"\033[15~")
            os.write(1, b"\033[?66l\033[?1000l\033[?1006l\033[?1l\033[?1049l")
    for flags in FLAGS:
        reports_release = flags & 2 and bool(result["query/kitty"])
        os.write(1, f"\033[>{flags}u".encode())
        try:
            for key in KEYS:
                index = f"{flags}-{key}"
                Path("audit-ready").write_text(index)
                # A terminal reply can overtake pending physical input. Fence
                # each chord with a separate F5 on the same keyboard stream.
                marker = rb"\033\[15(?:;1(?::1)?)?~"
                if reports_release:
                    marker += rb"\033\[15;1:3~"
                data = bytearray()
                while not (match := re.search(marker + rb"\Z", data)):
                    if not select.select([0], [], [], 6)[0]:
                        raise TimeoutError(f"{index} {data!r}")
                    data.extend(os.read(0, 4096))
                value = data[:match.start()].decode()
                if "\033[15" in value:
                    raise RuntimeError(f"late F5 in {index}: {value!r}")
                result["keys/" + index] = value
            # Without event reporting, the F5 press completes the sample.
            # Let QMP release it before the next mode can report releases.
            if not reports_release:
                time.sleep(.25)
        finally:
            os.write(1, b"\033[<u")
    return result


def guest_probe(directory, term, extensions=None):
    import compare

    path = directory / term
    path.mkdir()
    base = compare.EXTRA_GUI if term in compare.EXTRA_TERMS else compare.GUI
    if term == "tabby":
        base = compare.TABBY_GUI
    with compare.machine(path, base=base, display=(1024, 768)) as g:
        info = {}
        if extensions:
            g.shell("touch audit-" + extensions)
        compare.upload(g, term, info, False)
        g.shell("cat >vt_audit.py", Path(__file__).read_bytes())
        compare.command(g, "vt-audit")
        if extensions == "foot":
            for name, (_, event) in FOOT_INPUT.items():
                g.shell(f"timeout 8 sh -c 'until grep -Fxq {name} audit-ready 2>/dev/null; do sleep .02; done'")
                if event.startswith("wheel-"):
                    g.pointer(153, 117, event)
                    g.pointer(153, 117, event, False)
                    time.sleep(.15)
                else:
                    g.key(event)
                g.key("f5")
        for flags in FLAGS:
            for key in KEYS:
                index = f"{flags}-{key}"
                g.shell(f"timeout 8 sh -c 'until grep -Fxq {index} audit-ready 2>/dev/null; do sleep .02; done'")
                g.keys(key)
                g.key("f5")
        g.shell("timeout 10 sh -c 'until test -e vt-audit.done; do sleep .05; done'")
        data = json.loads(g.shell("cat vt-audit.done"))
        if "error" in data:
            raise RuntimeError(data["error"])
        result = data["value"]
        version = {"ghostty": "ghostty +version", "bcon": "./bcon --version",
                   "tabby": "cat tabby.version",
                   "foot": compare.foot_command() + " --version",
                   "kitty": compare.kitty_command() + " --version"}
        result["version"] = g.shell(version[term]).splitlines()[0]
        (directory / (term + ".json")).write_text(json.dumps(result, indent=2, ensure_ascii=False))
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pty", type=Path, help="write VT results from a fresh, disposable terminal")
    parser.add_argument("--reference", choices=["ghostty", "kitty", "foot", "tabby"], default="ghostty")
    args = parser.parse_args()
    if args.pty:
        saved = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            args.pty.write_text(json.dumps(probe(), indent=2, ensure_ascii=False))
        finally:
            os.write(1, RESET.encode())
            termios.tcsetattr(0, termios.TCSANOW, saved)
    else:
        import compare
        compare.prepare()
        if args.reference == "tabby":
            compare.prepare_tabby()
        if args.reference in compare.EXTRA_TERMS:
            compare.prepare_extra()
        subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", "target"],
                       cwd=compare.ROOT, check=True)
        directory = Path(tempfile.mkdtemp(prefix="vt-audit-", dir=compare.CACHE))
        print(directory, flush=True)
        group = {"tabby": "foot", "foot": "foot", "kitty": "kitty"}.get(args.reference)
        a, b = [guest_probe(directory, term, group) for term in ("bcon", args.reference)]
        print(f"{len(a) - 2} probes", a["version"], b["version"])
        for name in a:
            if a[name] != b[name]:
                print(name, repr(a[name]), repr(b[name]))
