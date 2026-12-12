#!/usr/bin/env python3
"""Build the checkout and test the displayed virtual console in a fresh overlay."""
import argparse
import os
from contextlib import contextmanager, suppress
import hashlib
import json
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import time

from PIL import Image

from screen import Font, bars, geometry, video, icons, gallery
from scenarios import DOCUMENT, OUTPUT, TUI

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
CACHE = ROOT / "work/qemu"
EDITORS = ("nvim", "lazyvim", "emacs", "doom")
CASES = ("input", "geometry", "history", "mouse", "wheel", "touchpad", "events", "clipboard", "alternate", "sixel", "kitty", "link",
         "unicode", "ime", "tmux", "nvim52", "bash", "zsh", *EDITORS, *OUTPUT, *TUI)


def wait_for(description, check, timeout=45):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.25)
    raise TimeoutError(description)


class Guest:
    def __init__(self, tmp, artifacts):
        self.tmp = tmp
        self.artifacts = artifacts
        self.channel = socket.socket(socket.AF_UNIX)
        self.channel.settimeout(15)

    def connect(self):
        wait_for("QMP socket", lambda: (self.tmp / "qmp").exists(), 10)
        self.channel.connect(str(self.tmp / "qmp"))
        self.reader = self.channel.makefile("rb")
        if "QMP" not in json.loads(self.reader.readline()):
            raise RuntimeError("Missing QMP greeting")
        self.qmp("qmp_capabilities")
        net = self.qmp("human-monitor-command", **{"command-line": "info usernet"})
        port = re.search(r"127\.0\.0\.1\s+(\d+)\s+\S+\s+22\b", net)[1]
        self.ssh = ["ssh", "-F", "/dev/null", "-p", port, "-i", str(CACHE / "key"),
                    "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes", "-o", "ConnectTimeout=5",
                    "-o", "StrictHostKeyChecking=accept-new", "-o", f"UserKnownHostsFile={self.tmp}/hosts",
                    "-o", "ControlMaster=auto", "-o", "ControlPersist=30",
                    "-S", str(self.tmp / "ssh"), "tester@127.0.0.1"]
        wait_for("SSH login", lambda: subprocess.run(
            self.ssh + ["true"], stderr=subprocess.DEVNULL).returncode == 0, 240)

    def qmp(self, command, **args):
        request = json.dumps({"execute": command, "arguments": args})
        self.channel.sendall((request + "\n").encode())
        while True:
            reply = json.loads(self.reader.readline())
            if "error" in reply:
                raise RuntimeError(reply["error"])
            if "return" in reply:
                return reply["return"]

    def shell(self, command, data=None, *, binary=False, timeout=90):
        output = subprocess.run(self.ssh + [command], input=data, stdout=subprocess.PIPE,
                                check=True, timeout=timeout).stdout
        return output if binary else output.decode()

    def screendump(self):
        path = self.tmp / "frame.ppm"
        if self.virgl:
            wait_for("GPU scanout", path.exists, 10)
            return path
        path.unlink(missing_ok=True)
        self.qmp("screendump", filename=str(path))
        return path

    def frame(self, label=None):
        with Image.open(self.screendump()) as image:
            frame = image.convert("RGB")
        if label is not None:
            frame.save(self.artifacts / (label + ".png"))
        return frame

    def expect(self, label, condition):
        wait_for("display " + label, lambda: condition(self.frame(label)))

    def key(self, *keys):
        self.qmp("send-key", keys=[{"type": "qcode", "data": k} for k in keys],
                 **{"hold-time": 50})
        time.sleep(0.12)

    def click_link(self, frame, row=0):
        x = round(45 * 32767 / frame.width)
        y = round((15 + 20*row) * 32767 / frame.height)
        ctrl = {"type": "qcode", "data": "ctrl"}
        # The USB tablet and keyboard have independent event queues.
        # Move first and hold Ctrl across both edges of the click.
        self.qmp("input-send-event", events=[
            {"type": "abs", "data": {"axis": "x", "value": x}},
            {"type": "abs", "data": {"axis": "y", "value": y}},
        ])
        time.sleep(.08)
        for event in [
            {"type": "key", "data": {"key": ctrl, "down": True}},
            {"type": "btn", "data": {"button": "left", "down": True}},
            {"type": "btn", "data": {"button": "left", "down": False}},
            {"type": "key", "data": {"key": ctrl, "down": False}},
        ]:
            self.qmp("input-send-event", events=[event])
            time.sleep(.08)

    def ready(self, label):
        self.expect(label, lambda im: has_color(im, (53, 184, 104), 1000))

    def upload(self):
        subprocess.run(["strip", "-o", self.tmp / "bcon", ROOT / "target/debug/bcon"], check=True)
        for name in ("start.sh", "worker.py", "scenarios.py", "touchpad.py"):
            shutil.copy(HERE / name, self.tmp / name)
        image = Image.new("RGB", (96, 48), "red")
        image.paste("blue", (48, 0, 96, 48))
        image.save(self.tmp / "colors.png")
        image.transpose(Image.Transpose.FLIP_LEFT_RIGHT).save(self.tmp / "reverse.png")
        shutil.copy(CACHE / "mono.ttf", self.tmp)
        video(self.tmp / "bars.y4m")
        archive = subprocess.check_output(["tar", "cf", "-", "bcon", "worker.py", "start.sh", "scenarios.py", "touchpad.py",
                                           "colors.png", "reverse.png", "mono.ttf", "bars.y4m"], cwd=self.tmp)
        self.shell("tar xf - && bash start.sh", archive)
        self.ready("alphabet")
        self.font = Font(Image.open(self.artifacts / "alphabet.png"))
        self.shell("touch calibrated")
        self.expect("boot", lambda im: has_color(im.crop((0, 0, 200, 28)), (53, 184, 104), 1000))
        self.pid = self.shell("cat bcon.pid").strip()
        self.health()

    def capture(self):
        self.key("ctrl", "shift", "s")
        data = self.shell("timeout 30 sh -c 'until ls bcon_screenshot_*.png >/dev/null 2>&1; "
                          "do sleep .2; done' && cat bcon_screenshot_*.png", binary=True)
        path = self.artifacts / "input-bcon.png"
        path.write_bytes(data)
        with Image.open(path) as image:
            if not has_color(image.convert("RGB"), (17, 153, 221), 1000):
                raise AssertionError("Missing blue strip in bcon screenshot")

    def health(self):
        self.shell(f'test "$(cat /sys/class/tty/tty0/active)" = tty2 && '
                   f'test "$(cat bcon.pid)" = {int(self.pid)} && kill -0 {int(self.pid)}')

    def keys(self, sequence):
        for chord in sequence.split():
            self.key(*chord.split("+"))

    def pointer(self, x, y, button=None, down=True):
        events = [{"type": "abs", "data": {"axis": axis, "value": round(p*32767/size)}}
                  for axis, p, size in (("x", x, self.display[0]), ("y", y, self.display[1]))]
        if button:
            events.append({"type": "btn", "data": {"button": button, "down": down}})
        self.qmp("input-send-event", events=events)
        time.sleep(.15)

    def words(self, label, *words):
        self.expect(label, lambda im: all(self.font.find(im, w) for w in words))

    def compose(self, name, position):
        self.shell("timeout 15 sh -c 'until grep -q fcitx5.IME.thread.started bcon.log; do sleep .2; done'")
        self.keys("ctrl+spc n i h o n g o")
        row = [position[1]]
        self.expect(name+"-preedit", lambda im: self.font.find(im, "にほんご", row) == position)
        self.key("spc")
        self.expect(name+"-conversion", lambda im: self.font.find(im, "日本語", row) == position)
        self.keys("ret ctrl+spc")

    def editor(self, name):
        emacs = name == "emacs"
        self.words(name, "riginal", "日本語")
        self.keys("ctrl+x 2" if emacs else "shift+semicolon s p l i t ret")
        if name == "lazyvim":
            # splitbelow can preserve the previous line's screen position.
            self.keys("g g")
        self.expect(name+"-split", lambda im: self.font.find(im, "日本語", range(16))
                    and self.font.find(im, "日本語", range(18, 36)))
        self.keys(("ctrl+s" if emacs else "slash") + " n e e d l e ret")
        self.expect(name+"-search", lambda im: self.font.find(im, "target")
                    and self.font.find(im, "日本語"))
        self.keys("ctrl+x 1 alt+shift+comma" if emacs else "shift+semicolon o n l y ret g g")
        self.expect(name+"-top", lambda im: self.font.find(im, "日本語", range(3))
                    and not self.font.find(im, "target"))
        edit = "a b c" if emacs else "i a b c esc"
        self.keys(edit)
        self.words(name+"-edit", "abcoriginal", "日本語")
        self.keys("ctrl+slash" if emacs else "u")
        self.expect(name+"-undo", lambda im: self.font.find(im, "riginal", range(3))
                    and not self.font.find(im, "abcoriginal"))
        if not emacs:
            self.key("i")
        self.keys("a b c")
        self.words(name+"-reedit", "abc", "riginal")
        x, y = self.font.find(self.frame(name+"-insert"), "riginal", range(3))
        self.compose(name, (x-1, y))
        if not emacs:
            self.key("esc")
        self.words(name+"-committed", "abc", "riginal", "日本語")
        self.keys("ctrl+x ctrl+s ctrl+x ctrl+c" if emacs else "shift+z shift+z")

    def interactive(self, name):
        if name == "casty":
            home = lambda im: has_color(im, (237, 91, 63), 2000)
            submitted = lambda im: has_color(im, (35, 150, 220), 10000)
            self.expect(name, home)
            self.pointer(80, 50, "left")
            self.pointer(80, 50, "left", False)
            self.keys("b c o n ret")
            self.expect("casty-submit", submitted)
            self.shell("grep -Fq 'GET /done.html?query=bcon HTTP' http.log")
            self.keys("alt+left")
            self.expect("casty-back", home)
            self.keys("alt+right")
            self.expect("casty-forward", submitted)
        elif name in ("mpv", "video"):
            self.expect(name, lambda im: bars(im, large=True))
            self.keys("shift+dot" if name == "mpv" else "dot")
            self.expect(name+"-next", lambda im: bars(im, reverse=True, large=True))
            self.keys("shift+comma" if name == "mpv" else "spc")
            self.expect(name+"-return", lambda im: bars(im, large=True))
        elif name == "yazi":
            def preview(im):
                return im.crop((638, 26, 1008, 320))
            self.expect(name, lambda im: bars(preview(im))
                        and im.crop((632, 65, 634, 695)).convert("L").getextrema()[0] > 80)
            self.keys("j j j j")
            self.expect("yazi-last", lambda im: bars(preview(im), reverse=True))
            self.keys("k")
            self.expect("yazi-text", lambda im: self.font.find(im, "preview") == (63, 1)
                        and im.crop((638, 48, 734, 76)).convert("L").getextrema()[1] < 40)
            self.keys("g g")
            self.expect("yazi-return", lambda im: bars(preview(im)))
        elif name == "lazygit":
            self.words(name, "Unstaged", "before", "after")
            self.keys("spc")
            self.words("lazygit-stage", "Staged", "before", "after")
            self.shell("git -C repo diff --quiet && test $(git -C repo diff --cached --name-only) = sample")
            self.keys("spc")
            self.words("lazygit-unstage", "Unstaged", "before", "after")
            self.shell("git -C repo diff --cached --quiet && test $(git -C repo diff --name-only) = sample")
        elif name == "btop":
            self.words(name, "cpu", "mem", "proc")
            self.keys("f b c o n ret")
            self.expect("btop-filter", lambda im: self.font.find(im, "bcon", range(12, 13))
                        and self.font.find(im, "bcon", range(14, 17))
                        and not self.font.find(im, "filter", range(12, 13)))
            self.keys("delete")
            self.words("btop-reset", "filter", "cpu", "Program")
        elif name == "zellij":
            self.words(name, "tester", "localhost")
            self.keys("ctrl+p r")
            self.expect("zellij-split", lambda im: self.font.find(im, "tester", range(2, 3))
                        and im.crop((502, 65, 504, 695)).convert("L").getextrema()[0] > 80)
            self.keys("e c h o spc r i g h t ret")
            self.expect("zellij-command", lambda im: self.font.find(im, "right", range(3, 4)) == (50, 3))
            self.keys("e x i t ret")
            self.expect("zellij-close", lambda im: self.font.find(im, "tester", range(1, 2)) == (0, 1)
                        and not self.font.find(im, "right"))
        else:
            raise ValueError(name)
        for chord in TUI[name][1]:
            self.key(*chord.split("+"))

    def case(self, name):
        self.health()
        if name in ("rg", "delta", "bash", "zsh"):
            start = int(self.shell("wc -l < bcon.log")) + 1
        self.shell(f"echo {name} > pending && mv pending request")
        self.shell(f"timeout 45 sh -c 'until test -e {name}.ready; do sleep .1; done'")
        self.health()
        expected = None
        if name == "input":
            self.expect(name, lambda im: has_color(im, (17, 153, 221), 1000))
            self.capture()
            for key in "bcon":
                self.key(key)
            expected = "bcon"
        elif name == "events":
            self.words(name, "events")
            self.pointer(103, 98, "right")
            self.pointer(103, 98, "right", False)
            self.pointer(103, 98, "wheel-up")
            self.pointer(103, 98, "wheel-up", False)
            self.shell("sudo modprobe uinput && sudo python3 touchpad.py tap")
            self.keys("up down left right home end pgup pgdn delete f1 f5 tab backspace ctrl+a shift+a")
            expected = ("\033[<2;10;5M\033[<2;10;5m\033[<64;10;5M\033[<0;10;5M\033[<0;10;5m"
                        "\033[A\033[B\033[D\033[C\033[H\033[F\033[5~\033[6~\033[3~\033OP\033[15~\t\x7f\x01A")
        elif name == "geometry":
            self.expect(name, geometry)
        elif name == "history":
            def live(im):
                return (self.font.numbered_rows(im, 11963)
                        and self.font.find(im, "日本語", [36]) == (6, 36)
                        and self.font.find(im, "finished", [36]) == (13, 36))

            self.expect(name, live)
            self.pointer(450, 200, "wheel-up")
            self.pointer(450, 200, "wheel-up", False)
            self.expect(name + "-up", lambda im: self.font.numbered_rows(im, 11960))
            self.pointer(450, 200, "wheel-down")
            self.pointer(450, 200, "wheel-down", False)
            self.expect(name + "-down", live)
        elif name in ("wheel", "touchpad"):
            self.words(name, "bottom")
            if name == "wheel":
                self.pointer(150, 120, "wheel-up")
                self.pointer(150, 120, "wheel-up", False)
            else:
                self.shell("sudo modprobe uinput && (sudo timeout 60 python3 touchpad.py "
                           ">pad.log 2>&1 </dev/null &)")
            self.expect(name+"-up", lambda im: self.font.find(im, "scrollback")
                        and not self.font.find(im, "bottom"))
            if name == "wheel":
                self.pointer(150, 120, "wheel-down")
                self.pointer(150, 120, "wheel-down", False)
            else:
                self.shell("touch scroll-back")
            self.words(name+"-down", "bottom")
        elif name == "mouse":
            self.words(name, "dragtext")
            self.pointer(11, 15, "left")
            self.pointer(50, 15)
            self.pointer(83, 15)
            self.frame("mouse-select")
            self.pointer(83, 15, "left", False)
            self.pointer(110, 38, "middle")
            self.pointer(110, 38, "middle", False)
            expected = "dragtext"
        elif name == "alternate":
            self.expect(name, lambda im: has_color(im, (237, 91, 63), 1000))
        elif name in ("sixel", "kitty"):
            self.expect(name, lambda im: color_bars(im, name))
        elif name in ("link", "clipboard"):
            self.expect(name, lambda im: not has_color(im, (53, 184, 104), 1000)
                        and im.crop((0, 0, 180, 30)).convert("L").getextrema()[1] > 120)
            if name == "link":
                self.click_link(self.frame("before-click"))
                output = self.shell("ls --hyperlink=always link-target.txt")
                expected = re.search(r"8;;(file://[^\x07\x1b]+)", output)[1]
            else:
                expected = "bcon-52"
            self.key("ctrl", "shift", "v")
        elif name in ("bash", "zsh"):
            self.words(name, "shell")
            self.keys("e c h o spc")
            self.compose(name, (18, 0))
            self.key("ret")
            self.expect(name+"-echo", lambda im: self.font.find(im, "日本語", [1]) == (0, 1))
            for key in "false":
                self.key(key)
            self.key("ret")
            markers = r"prompt started.*prompt ended.*command execution started.*exit_code=Some\(1\)"
            wait_for("OSC 133 A/B/C/D", lambda: re.search(
                markers, self.shell(f"tail -n +{start} bcon.log"), re.S), 8)
            for key in "exit 0":
                if key == " ":
                    key = "spc"
                self.key(key)
            self.key("ret")
        elif name in ("tmux", "nvim52"):
            self.expect(name, visible_text)
            self.key("ctrl", "shift", "v")
            expected = "tmux52" if name == "tmux" else "nvim52"
        elif name == "unicode":
            self.expect(name, lambda im: self.font.find(im, "日本語", [0]) == (0, 0) and unicode_glyphs(im))
        elif name == "ime":
            self.keys("ctrl+spc n i h o n g o")
            self.expect("ime-before-cancel", lambda im: self.font.find(im, "にほんご", [0]) == (7, 0))
            self.keys("esc ctrl+spc")
            self.expect("ime-cancel", lambda im: im.crop((88, 8, 158, 28)).convert("L").getextrema()[1] < 40)
            self.compose(name, (7, 0))
            expected = "日本語"
        elif name in EDITORS:
            self.editor(name)
        elif name in TUI:
            self.interactive(name)
        elif name in OUTPUT:
            if name in ("chafa", "timg"):
                self.expect(name, bars)
            elif name == "ucs":
                self.expect(name, visible_text)
            else:
                words = {"rg": ("worker", "def", "run"), "delta": ("sample", "before", "after"),
                         "fastfetch": ("Debian", "Linux", "bcon"), "starship": ("master",),
                         "eza": ("colors.png", "worker.py")}
                self.words(name, *words[name])
            if name == "eza":
                self.expect(name, icons)
            if name == "delta":
                self.expect(name, lambda im: im.crop((8, 57, 1008, 59)).convert("L").getextrema()[0] > 80)
            if name in ("rg", "delta"):
                log = self.shell(f"tail -n +{start} bcon.log")
                if log.count("OSC dispatch: cmd=8,") < 2:
                    raise AssertionError("Missing OSC 8 link pair")
                self.click_link(self.frame(name), row=1 if name == "delta" else 0)
                self.keys("ctrl+shift+v")
                expected = ("file:///home/tester/repo/sample" if name == "delta"
                            else "file://localhost/home/tester/worker.py#1")
            if name == "ucs":
                report = self.shell("cat width.json")
                data = json.loads(report)
                version = data["unicode_version"]
                wide = data["test_results"]["unicode_wide_results"][version]
                if not wide["n_total"]:
                    raise AssertionError("Empty Unicode report")
                self.width = {"unicode": version, "tested": wide["n_total"], "mismatches": wide["n_errors"]}
                (self.artifacts / "width.json").write_text(report)
        if name not in EDITORS and name not in TUI and name not in ("bash", "zsh"):
            self.key("ret")
        if name == "alternate":
            self.expect("restored", lambda im: has_color(im, (179, 89, 206), 1000)
                        and not has_color(im, (237, 91, 63), 1000))
            self.key("ret")
        self.shell(f"timeout 45 sh -c 'until test -e {name}.done; do sleep .1; done'")
        if name in EDITORS:
            actual = self.shell("cat edit.txt")
            expected = "abc日本語" + DOCUMENT
        elif expected is not None:
            actual = self.shell(f"cat {name}.received")
        if expected is not None and actual != expected:
            raise AssertionError(f"expected {expected!r}, got {actual!r}")
        self.ready(name + "-after")
        if name in TUI or name in EDITORS or name in ("chafa", "timg", "kitty", "sixel"):
            # Exclude the status strip and mouse pointer at the upper left.
            self.expect(name + "-after", lambda im: im.crop((320, 8, 1008, 748)).getbbox() is None
                        and im.crop((8, 160, 320, 748)).getbbox() is None)
        self.health()


def visible_text(image):
    # A steady block cursor alone occupies 200 pixels.
    return not has_color(image, (53, 184, 104), 1000) and sum(image.convert("L").histogram()[80:]) > 270


def unicode_glyphs(image):
    def pixels(x, match):
        region = image.crop((x, 28, x+20, 48))
        return sum(n for n, rgb in region.getcolors(400) if match(*rgb))

    # Emoji, regional indicator pair, and VS16 heart in their own two-cell slots.
    return (pixels(8, lambda r, g, b: r > 180 and g > 120 and b < 100) > 40
            and pixels(38, lambda r, g, b: min(r, g, b) > 220) > 60
            and pixels(38, lambda r, g, b: r > 150 and g < 90 and b < 120) > 10
            and pixels(68, lambda r, g, b: r > 180 and g < 90 and b < 90) > 80)


def has_color(image, color, minimum):
    counts = image.crop((0, 0, 320, 100)).getcolors(32000)
    return any(rgb == color and count >= minimum for count, rgb in counts)


def color_bars(image, name):
    # img2sixel quantizes 255 to 247 with the Debian default palette.
    width, height = (96, 48) if name == "sixel" else (32, 24)
    area = image.crop((0, 0, 128, 80))
    pixels = area.load()
    matches = 0
    for y in range(area.height):
        for x in range(area.width - width // 2):
            red, green, blue = pixels[x, y]
            if red >= 245 and green <= 10 and blue <= 10:
                red, green, blue = pixels[x + width // 2, y]
                if blue >= 245 and red <= 10 and green <= 10:
                    matches += 1
    return matches >= width * height * 0.45


def virgl_environment(tmp, display):
    capture = tmp / "capture.so"
    subprocess.run(["cc", "-shared", "-fPIC", HERE / "virgl.c", "-o", capture,
                    "-lSDL2", "-lGL", "-ldl"], check=True)
    env = dict(os.environ, SDL_VIDEODRIVER="offscreen", SDL_AUDIODRIVER="dummy",
               EGL_PLATFORM="surfaceless", BCON_FRAME=str(tmp / "frame.ppm"),
               BCON_WIDTH=str(display[0]), BCON_HEIGHT=str(display[1]),
               LD_PRELOAD=str(capture))
    # Mesa can probe a stale WSLg X socket even with SDL offscreen.
    for variable in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"):
        env.pop(variable, None)
    libraries = env.get("LD_LIBRARY_PATH", "").split(":")
    overlay = CACHE / "gl/usr/lib/x86_64-linux-gnu"
    if overlay.exists():
        libraries.insert(0, str(overlay))
        if "QEMU_MODULE_DIR" in env:
            modules = tmp / "modules"
            modules.mkdir()
            for root in (overlay / "qemu", Path(env["QEMU_MODULE_DIR"])):
                for lib in root.glob("*.so"):
                    link = modules / lib.name
                    if not link.exists():
                        link.symlink_to(lib.resolve())
            env["QEMU_MODULE_DIR"] = str(modules)
    if Path("/dev/dxg").exists():
        libraries.append("/usr/lib/wsl/lib")
        env["GALLIUM_DRIVER"] = "d3d12"
        env["LD_PRELOAD"] += ":/usr/lib/wsl/lib/libd3d12core.so:/usr/lib/wsl/lib/libd3d12.so"
    env["LD_LIBRARY_PATH"] = ":".join(filter(None, libraries))
    return env


@contextmanager
def machine(artifacts, provision=None, *, base=None, display=(1024, 768), virgl=False, audio=False):
    with tempfile.TemporaryDirectory(prefix="bcon-") as directory:
        tmp = Path(directory)
        if base is None:
            base = CACHE / ("base.qcow2" if provision else "apps.qcow2")
        disk = provision or tmp / "disk"
        network = "user,model=virtio-net-pci,"
        if not provision:
            network += "restrict=on,"
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2",
                        "-b", base, disk], check=True)
        env = virgl_environment(tmp, display) if virgl else None
        adapter = "virtio-vga-gl" if virgl else "virtio-vga"
        cmd = ["qemu-system-x86_64", "-machine", "q35,accel=kvm:tcg", "-cpu", "max", "-smp", "4", "-m", "4096",
               "-display", "sdl,gl=on" if virgl else "none", "-vga", "none",
               "-device", f"{adapter},xres={display[0]},yres={display[1]}",
               "-device", "qemu-xhci", "-device", "usb-tablet", "-no-reboot",
               "-nic", network + "hostfwd=tcp:127.0.0.1:0-:22",
               "-drive", f"file={disk},if=virtio,format=qcow2",
               "-qmp", f"unix:{tmp}/qmp,server=on,wait=off", "-serial", f"file:{artifacts}/serial.log"]
        if audio:
            cmd.extend(["-audiodev", f"wav,id=av,path={artifacts}/audio.wav,out.frequency=48000",
                        "-device", "intel-hda", "-device", "hda-output,audiodev=av"])
        with (artifacts / "qemu.log").open("w") as log, subprocess.Popen(cmd, stderr=log, env=env) as vm:
            guest = Guest(tmp, artifacts)
            guest.virgl = virgl
            guest.vm = vm
            guest.display = display
            try:
                guest.connect()
                yield guest
            finally:
                with suppress(Exception):
                    guest.frame("last")
                if not provision and hasattr(guest, "ssh") and vm.poll() is None:
                    with suppress(Exception):
                        (artifacts / "bcon.log").write_text(guest.shell("cat bcon.log"))
                    with suppress(Exception):
                        (artifacts / "pad.log").write_text(guest.shell("cat pad.log 2>/dev/null || true"))
                        journal = guest.shell("sudo journalctl -b -u getty@tty2 --no-pager")
                        (artifacts / "getty.log").write_text(journal)
                if hasattr(guest, "reader"):
                    guest.reader.close()
                guest.channel.close()
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
                if audio and (artifacts / "audio.wav").exists():
                    # Some QEMU builds leave zero-length fields on SIGTERM.
                    with (artifacts / "audio.wav").open("r+b") as out:
                        size = out.seek(0, 2)
                        if size >= 44:
                            out.seek(4)
                            out.write((size - 8).to_bytes(4, "little"))
                            out.seek(40)
                            out.write((size - 44).to_bytes(4, "little"))


def guest_units(artifacts):
    """Run tests that need a login seat or another UID inside the disposable VM."""
    build = subprocess.check_output(
        ["cargo", "test", "--locked", "--bin", "bcon", "--no-run",
         "--message-format=json-render-diagnostics"], cwd=ROOT)
    binary, = [msg["executable"] for msg in map(json.loads, build.splitlines())
               if msg.get("executable") and msg["profile"]["test"]]
    with machine(artifacts) as guest:
        subprocess.run(["strip", "-o", guest.tmp / "unit", binary], check=True)
        guest.shell("cat >unit && chmod +x unit", (guest.tmp / "unit").read_bytes())
        for label, command in (
            ("user", "env BCON_TEST_USER=tester ./unit authenticated_pane_pty --ignored"),
            ("login", "sudo env BCON_TEST_USER=tester ./unit authenticated_pane_pty --ignored"),
        ):
            output = guest.shell(f"{command} >{label}.log 2>&1; cat {label}.log")
            (artifacts / f"{label}.log").write_text(output)
            if "test result: ok. 1 passed" not in output:
                raise AssertionError(output)
            print("PASS", label, flush=True)
        guest.shell("bash -s -- unit", (HERE / "start.sh").read_bytes())
        output = guest.shell("timeout 30 sh -c 'until grep -qs test.result bcon.log; "
                             "do sleep .2; done'; cat bcon.log")
        if "test result: ok. 1 passed" not in output:
            raise AssertionError(output)
        print("PASS seat", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--only", nargs="+", choices=CASES, default=CASES)
    group.add_argument("--guest-unit", action="store_true", help="test PTY ownership and libseat in the guest")
    args = parser.parse_args()
    if not (CACHE / "base.qcow2").exists():
        parser.error("run bash tests/automation/qemu/prepare.sh first")
    artifacts = Path(tempfile.mkdtemp(prefix="run-", dir=CACHE))
    print(artifacts, flush=True)
    if args.guest_unit:
        return guest_units(artifacts)
    result = {
        "cases": {},
        "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
        "dirty": bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT)),
    }
    stage = "build"
    try:
        subprocess.run(["cargo", "build", "--locked", "--target-dir", ROOT / "target"],
                       cwd=ROOT, check=True)
        stage = "boot"
        with machine(artifacts) as guest:
            guest.upload()
            result["sha256"] = hashlib.sha256((guest.tmp / "bcon").read_bytes()).hexdigest()
            result["kvm"] = guest.qmp("query-kvm")["enabled"]
            result["renderer"] = guest.shell("grep 'Renderer: ' bcon.log | head -1").strip()
            result["guest"] = guest.shell(
                "uname -r; dpkg-query -W libsixel-bin fcitx5-mozc emacs-nox; "
                ".local/bin/nvim --version | head -1").splitlines()
            for stage in dict.fromkeys(args.only):
                guest.case(stage)
                if stage == "ucs":
                    result["width"] = guest.width
                    print("Unicode width", guest.width, flush=True)
                    if guest.width["mismatches"]:
                        raise AssertionError("Unicode width mismatch, see width.json")
                result["cases"][stage] = "pass"
                print("PASS", stage, flush=True)
    except Exception as error:
        result["failed"] = stage
        result["error"] = str(error)
        raise
    finally:
        (artifacts / "result.json").write_text(json.dumps(result, indent=2) + "\n")
        gallery(artifacts)


if __name__ == "__main__":
    main()
