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

from PIL import Image, ImageChops

from screen import Font, bars, geometry, video, icons, gallery
from scenarios import DOCUMENT, OUTPUT, TUI

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
CACHE = ROOT / "work/qemu"
EDITORS = ("nvim", "lazyvim", "emacs", "doom")
CASES = ("input", "key-modes", "kitty-state", "kitty-keys", "kitty-pad", "paste-bytes", "drag-history", "copy-history", "vt", "geometry", "wide-cursor", "row-damage", "history", "mouse", "wheel", "touchpad", "events", "split-drag", "word-search", "path-paste", "sized-text", "url-copy", "clipboard", "alternate", "sixel", "kitty", "kitty-shm", "planes", "link", "eza-link",
         "unicode", "ime", "ime-search", "ime-edge", "ime-bottom", "split-load", "ime-flag", "tmux-panes", "fetch-logo", "tmux", "nvim52", "bash", "zsh", *EDITORS, *OUTPUT, *TUI)


def check_flip_timeouts(log):
    """A recovered modeset can leave a correct frame after a stalled flip."""
    with log.open(errors="replace") as lines:
        for line in lines:
            if re.search(r"DRM page flips? .*?(timed out|timeout|timing out)", line):
                raise AssertionError(f"{log}: {line.strip()}")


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
        self.rotation = 0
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
        if self.rotation:
            # The configured rotation is clockwise. Compare in logical coordinates.
            frame = frame.rotate(self.rotation, expand=True)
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

    def enable_kitty_shm(self):
        """Compatibility hook for casty's runner. Shared memory works by default."""

    def upload(self, *, installed=False, release=False, calibrate=True):
        if not installed:
            profile = "release" if release else "debug"
            subprocess.run(["strip", "-o", self.tmp / "bcon", ROOT / "target" / profile / "bcon"], check=True)
        for name in ("start.sh", "worker.py", "scenarios.py", "touchpad.py"):
            shutil.copy(HERE / name, self.tmp / name)
        shutil.copy(HERE.parent / "kitty-shm-login.py", self.tmp)
        image = Image.new("RGB", (96, 48), "red")
        image.paste("blue", (48, 0, 96, 48))
        # The GdkPixbuf backend in some img2sixel builds only starts
        # decoding once its input buffer fills, even for a complete PNG.
        image.save(self.tmp / "colors.png", compress_level=0 if installed else 6)
        image.transpose(Image.Transpose.FLIP_LEFT_RIGHT).save(self.tmp / "reverse.png")
        shutil.copy(CACHE / "mono.ttf", self.tmp)
        video(self.tmp / "bars.y4m")
        files = ["worker.py", "start.sh", "scenarios.py", "touchpad.py", "kitty-shm-login.py",
                 "colors.png", "reverse.png", "mono.ttf", "bars.y4m"]
        if not installed:
            files.append("bcon")
        archive = subprocess.check_output(["tar", "cf", "-", *files], cwd=self.tmp)
        self.shell("tar xf - && bash start.sh" + (" installed" if installed else ""), archive)
        # The fourth row starts at y=98 with the automatic 4K font.
        self.expect("alphabet", lambda im: has_color(im.crop((0, 48, 320, 148)), (53, 184, 104), 1000))
        # The screen reader assumes the pinned font and its 10x20 grid.
        if calibrate:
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
            if image.convert("RGBA").getchannel("A").getextrema() != (255, 255):
                raise AssertionError("Non-opaque pixels in bcon screenshot")
            logical = self.display[::-1] if self.rotation in (90, 270) else self.display
            if image.size != logical:
                raise AssertionError(f"Screenshot dimensions {image.size} differ from {logical}")
            if not has_color(image.convert("RGB").crop((8, 8, 208, 28)), (17, 153, 221), 1000):
                raise AssertionError("Missing blue strip in bcon screenshot")

    def health(self):
        self.shell(f'test "$(cat /sys/class/tty/tty0/active)" = tty2 && '
                   f'test "$(cat bcon.pid)" = {int(self.pid)} && kill -0 {int(self.pid)}')

    def keys(self, sequence):
        for chord in sequence.split():
            self.key(*chord.split("+"))

    def pointer(self, x, y, button=None, down=True):
        width, height = self.display
        if self.rotation == 90:
            x, y = width - 1 - y, x
        elif self.rotation == 180:
            x, y = width - 1 - x, height - 1 - y
        elif self.rotation == 270:
            x, y = y, height - 1 - x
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
        # The guest profile includes Mozc in the active group.
        self.shell("timeout 5 sh -c 'until grep -q IME:.requested.Mozc.preload bcon.log; do sleep .1; done'")
        self.keys("ctrl+spc n i h o n g o")
        row = [position[1]]
        self.expect(name+"-preedit", lambda im: self.font.find(im, "にほんご", row) == position)
        self.key("spc")
        self.expect(name+"-conversion", lambda im: self.font.find(im, "日本語", row) == position)
        self.keys("ret ctrl+spc")

    def editor(self, name):
        emacs = name == "emacs"
        self.words(name, "riginal", "日本語")
        # Complete a unique filename without opening it or modifying the buffer.
        self.shell("touch bconcomplete.txt")
        self.keys("ctrl+x ctrl+f" if emacs else "shift+semicolon e spc")
        self.keys("b c o n c o m tab")
        self.words(name+"-completion", "bconcomplete.txt")
        self.keys("ctrl+g" if emacs else "esc")
        self.shell("rm bconcomplete.txt")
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
        # Park Vim's block cursor on the space before the Japanese text.
        # Reverse video changes the thin strokes of the final inserted c.
        self.keys("a b c" if emacs else "i a b c esc")
        if name == "doom":
            # Give Evil time to distinguish Escape from an Alt prefix.
            # Otherwise Esc w can leave the following h and u in the text.
            time.sleep(0.3)
        if not emacs:
            self.keys("w h")
        self.words(name+"-edit", "abcoriginal", "日本語")
        self.keys("ctrl+slash" if emacs else "u")
        self.expect(name+"-undo", lambda im: self.font.find(im, "riginal", range(3))
                    and not self.font.find(im, "abc", range(3)))
        if not emacs:
            self.key("i")
        self.keys("a b c")
        self.words(name+"-reedit", "abc", "riginal")
        # LazyVim can insert completion preview text after the caret.
        x, y = self.font.find(self.frame(name+"-insert"), "abc", range(3))
        self.compose(name, (x+3, y))
        if not emacs:
            self.key("esc")
        self.words(name+"-committed", "abc", "riginal", "日本語")
        self.keys("ctrl+x ctrl+s ctrl+x ctrl+c" if emacs else "shift+z shift+z")

    def interactive(self, name):
        if name == "casty":
            home = lambda im: browser_page(im, (237, 91, 63))
            submitted = lambda im: browser_page(im, (35, 150, 220))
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
            self.expect(name, lambda im: player_frame(im))
            self.keys("shift+dot" if name == "mpv" else "dot")
            self.expect(name+"-next", lambda im: player_frame(im, reverse=True))
            self.keys("shift+comma" if name == "mpv" else "spc")
            self.expect(name+"-return", lambda im: player_frame(im))
        elif name == "yazi":
            def preview(im, reverse=False):
                return (bars(im.crop((638, 28, 734, 76)), reverse=reverse)
                        and divider(im, 632, 65, 695))

            self.expect(name, preview)
            def image_counts():
                log = self.shell("grep -E 'image decode complete|Image texture uploaded' bcon.log || true")
                return {key: log.count(label) for key, label in (
                    ("sixel_decodes", "Sixel image decode complete"),
                    ("kitty_decodes", "Kitty image decode complete"),
                    ("texture_uploads", "Image texture uploaded"))}

            before = image_counts()
            highlight = self.frame().getpixel((500, 38))
            # Keep observations, not full screenshots, while waiting for
            # the fifth row and the matching image to appear together.
            samples = []
            for step in range(4):
                sent = time.monotonic()
                self.qmp("send-key", keys=[{"type": "qcode", "data": "j"}],
                         **{"hold-time": 15})
                while True:
                    time.sleep(0.01)
                    im = self.frame()
                    now = time.monotonic()
                    selected = im.getpixel((500, 118)) == highlight
                    blank = im.crop((638, 48, 734, 76)).convert("L").getextrema()[1] < 40
                    samples.append((now, selected and blank, selected and preview(im)))
                    if step < 3 and now - sent >= 0.04:
                        break
                    if step == 3 and selected and preview(im, True):
                        break
                    if now - sent > 8:
                        im.save(self.artifacts / "yazi-stalled.png")
                        raise TimeoutError("reverse.png after rapid navigation")
            im.save(self.artifacts / "yazi-last.png")
            # Attribute each sampled blank to the interval until the next
            # capture. Text previews on intermediate rows are intentional.
            blank_time = sum(end - start for (start, blank, _), (end, _, _)
                             in zip(samples, samples[1:]) if blank)
            report = dict(last_key_ms=round((now - sent) * 1000, 1),
                          samples=len(samples),
                          blank_on_last_ms=round(blank_time * 1000, 1),
                          old_on_last=sum(old for _, _, old in samples))
            report.update({k: n - before[k] for k, n in image_counts().items()})
            (self.artifacts / "yazi-rapid.json").write_text(json.dumps(report) + "\n")
            print("Yazi rapid navigation", report, flush=True)
            self.keys("k")
            self.expect("yazi-text", lambda im: self.font.find(im, "preview") == (63, 1)
                        and im.crop((638, 48, 734, 76)).convert("L").getextrema()[1] < 40)
            self.keys("g g")
            self.expect("yazi-return", preview)
            self.keys("pgdn pgdn")
            self.expect("yazi-scroll", lambda im: self.font.find(im, "tailmarker") == (63, 1)
                        and self.font.find(im, "65.txt", [35]) == (18, 35)
                        and divider(im, 632, 65, 695)
                        and im.crop((638, 48, 734, 76)).convert("L").getextrema()[1] < 40)
            self.keys("g g")
            self.expect("yazi-top", preview)
        elif name == "lazygit":
            def diff_view(label, state):
                self.expect(label, lambda im: divider(im, 352, 110, 685)
                            and all(self.font.find(im, word) for word in (state, "before", "after")))

            diff_view(name, "Unstaged")
            self.keys("spc")
            diff_view("lazygit-stage", "Staged")
            self.shell("git -C repo diff --quiet && test $(git -C repo diff --cached --name-only) = sample")
            self.keys("spc")
            diff_view("lazygit-unstage", "Unstaged")
            self.shell("git -C repo diff --cached --quiet && test $(git -C repo diff --name-only) = sample")
        elif name == "btop":
            self.words(name, "cpu", "mem", "proc")
            self.keys("f b c o n ret")
            self.expect("btop-filter", lambda im: self.font.find(im, "bcon", range(12, 13))
                        and self.font.find(im, "bcon", range(14, 17))
                        and not self.font.find(im, "filter", range(12, 13))
                        and divider(im, 462, 288, 712)
                        and im.crop((490, 388, 994, 688)).getbbox() is None)
            self.keys("delete")
            self.expect("btop-reset", lambda im: self.font.find(im, "filter", [12])
                        and divider(im, 462, 288, 712)
                        and im.crop((490, 388, 994, 688)).convert("L").getextrema()[1] > 100)
        elif name == "zellij":
            self.words(name, "tester", "localhost")
            self.keys("ctrl+p r")
            self.expect("zellij-split", lambda im: self.font.find(im, "tester", range(2, 3))
                        and im.crop((502, 65, 504, 695)).convert("L").getextrema()[0] > 80)
            self.keys("e c h o spc r i g h t ret")
            self.expect("zellij-command", lambda im: self.font.find(im, "right", range(3, 4)) == (50, 3))
            self.keys("alt+left e c h o spc w e s t ret")
            self.expect("zellij-west", lambda im: self.font.find(im, "west", [3]) == (0, 3)
                        and self.font.find(im, "right", [3]) == (50, 3)
                        and divider(im, 502, 65, 695))
            self.keys("alt+right e x i t ret")
            self.expect("zellij-close", lambda im: self.font.find(im, "tester", range(1, 2)) == (0, 1)
                        # The random session name in the header can match "right".
                        and not self.font.find(im, "right", range(1, 36))
                        and self.font.find(im, "west", [2]) == (0, 2)
                        and not divider(im, 502, 65, 695))
        else:
            raise ValueError(name)
        for chord in TUI[name][1]:
            self.key(*chord.split("+"))

    def confirm_paste(self, enabled):
        start = int(self.shell("wc -l < bcon.log")) + 1
        edit = "/^ime = true/a confirm_multiline_paste = true" if enabled else "/^confirm_multiline_paste =/d"
        self.shell(f"sed -i '{edit}' .config/bcon/config.toml")
        self.shell(f"timeout 5 sh -c 'until tail -n +{start} bcon.log | grep -q Config.reload.complete; do sleep .1; done'")

    def case(self, name):
        self.health()
        if name == "vt":
            for attempt in range(3):
                self.shell("sudo timeout 4 chvt 1 && test $(cat /sys/class/tty/tty0/active) = tty1")
                time.sleep(0.3)
                # Leave the first two returns idle. On the last one, require
                # fresh PTY output before any key can trigger another frame.
                if attempt == 2:
                    self.shell("echo vt > pending && mv pending request && "
                               "timeout 10 sh -c 'until test -e vt.ready; do sleep .1; done'")
                self.shell("sudo timeout 4 chvt 2")
                if attempt == 2:
                    self.expect("vt-hidden", lambda im: has_color(im, (17, 153, 221), 1000))
                    self.health()
                    self.key("ret")
                self.ready(f"vt-{attempt}")
                self.health()
            return
        if name in ("bash", "zsh"):
            start = int(self.shell("wc -l < bcon.log")) + 1
        if name == "yazi":
            # Scroll a real directory past one full viewport.
            self.shell('for i in $(seq 10 65); do echo tailmarker >images/z$i.txt; done')
        if name == "paste-confirm":
            self.confirm_paste(True)
        self.shell(f"echo {name} > pending && mv pending request")
        self.shell(f"timeout 45 sh -c 'until test -e {name}.ready; do sleep .1; done'")
        self.health()
        expected = None
        if name == "planes":
            def picture(im, stage):
                colors = [(255, 0, 0), (0, 0, 255)]
                if stage % 2:
                    colors.reverse()
                if stage == 5:
                    if not self.font.find(im, "subtitle", rows=[11]):
                        return False
                    # Only the text cells can differ from the uniform bars.
                    im = im.copy()
                    im.paste(colors[0], (48, 228, 128, 248))
                if stage == 4:
                    colors[0] = (0, 0, 0)
                return (all(im.crop((x, 108, x + 500, 608)).getcolors(1) == [(250000, color)]
                            for x, color in zip((8, 508), colors))
                        and (self.font.find(im, "guard") if stage in (2, 3, 5, 6)
                             else im.getbbox() == (508 if stage == 4 else 8, 108, 1008, 608)))
            for i in range(7):
                self.expect(f"planes-{i}", lambda im: picture(im, i))
                if i == 0:
                    self.shell("grep -q 'KMS layout Some.*Direct.*release fence=true' bcon.log")
                self.key("ret")
            # The pinned virtio guest supports direct scanout and output fences.
            # Pixels alone cannot distinguish successful promotion from fallback.
            self.shell("grep -q 'KMS layout Some.*Direct.*release fence=true' bcon.log && "
                       "grep -q 'KMS layout None.*release fence=true' bcon.log")
            self.expect("planes-removed", lambda im: self.font.find(im, "guard")
                        and self.font.find(im, "subtitle", rows=[11])
                        and not im.crop((8, 108, 1008, 228)).getbbox()
                        and not im.crop((8, 248, 1008, 608)).getbbox())
        elif name == "input":
            self.expect(name, lambda im: has_color(im, (17, 153, 221), 1000))
            self.capture()
            for key in "bcon":
                self.key(key)
            expected = "bcon"
        elif name == "kitty-pad":
            self.words(name, "keypad")
            # Ctrl+0 alone resets the font. Super+Ctrl+0 belongs to the PTY.
            self.keys("q meta_r+a meta_r+ctrl+0 kp_enter")
            expected = ("\x1b[57450;9u\x1b[97;9u\x1b[97;9:3u\x1b[57450;1:3u"
                        "\x1b[57450;9u\x1b[57442;13u\x1b[48;13u\x1b[48;13:3u"
                        "\x1b[57442;9:3u\x1b[57450;1:3u"
                        "\x1b[57414u\x1b[57414;1:3u\x1b[13u")
        elif name in ("paste-bytes", "paste-confirm"):
            self.words(name, "Plain")
            if name == "paste-confirm":
                # Wait for the red confirmation toast. Esc must remove it
                # without sending any bytes or advancing to bracketed mode.
                def prompt(im):
                    r, g, b = im.getpixel((710, 705))
                    return r > 80 and r > 2 * max(g, b)
                self.keys("ctrl+shift+v")
                self.expect(name + "-prompt", prompt)
                self.key("esc")
                self.expect(name + "-cancel", lambda im: not prompt(im) and not self.font.find(im, "Bracket"))
                self.keys("ctrl+shift+v")
                self.expect(name + "-again", prompt)
            self.keys("ctrl+shift+v")
            self.words(name + "-bracket", "Bracket")
            self.keys("ctrl+shift+v")
            expected = "a\rb\rc\rd   Z\x1b[200~a\r\nb\nc\rd   \x1b[201~"
        elif name == "copy-history":
            self.words(name, "row089")
            self.keys("ctrl+shift+spc v g")
            self.expect(name + "-selected", lambda im: im.getpixel((208, 8)) != (0, 0, 0))
            self.keys("ctrl+shift+c esc ctrl+shift+v")
            expected = "ok"
        elif name == "drag-history":
            self.words(name, "row089")
            self.pointer(63, 738, "left")
            self.pointer(13, 10)
            time.sleep(.55)
            self.frame(name + "-scroll")
            self.pointer(13, 10, "left", False)
            self.keys("ctrl+shift+v")
            expected = "ok"
        elif name == "kitty-state":
            def toast(im, error):
                red, _, blue = im.getpixel((im.width - 40, im.height - 40))
                return red > blue if error else blue > red
            self.expect(name, lambda im: has_color(im, (17, 153, 221), 1000) and toast(im, False))
            self.key("ret")
            self.expect(name + "-update", lambda im: not has_color(im, (17, 153, 221), 1000)
                        and toast(im, True) and not im.crop((im.width - 160, im.height - 130,
                                                            im.width - 24, im.height - 90)).getbbox())
            self.key("ret")
            self.expect(name + "-close", lambda im: not im.crop((im.width - 160, im.height - 80,
                                                               im.width - 24, im.height - 20)).getbbox())
            self.key("ret")
        elif name == "key-modes":
            for label in ("disabled", "enabled"):
                self.words(label, label)
                if label == "disabled":
                    self.expect("dec-rectangle", lambda im:
                                im.crop((118, 68, 198, 128)).getcolors(1) == [(4800, (17, 153, 221))]
                                and im.crop((18, 68, 98, 128)).getcolors(1) == [(4800, (0, 0, 0))])
                self.qmp("send-key", keys=[{"type": "qcode", "data": "a"}], **{"hold-time": 800})
                time.sleep(1)
                self.keys("ret backspace delete")
            expected = "ok"
        elif name == "kitty-keys":
            self.words(name, "alternate")
            self.keys("shift+a shift+3")
            expected = "\x1b[97:65;2u\x1b[51:35;2u"
        elif name == "events":
            self.words(name, "events")
            # Hold past the 400 ms repeat delay, then unmute with a fresh press.
            start = int(self.shell("wc -l < bcon.log")) + 1
            def toggle_events():
                return re.findall(r"Notifications (muted|unmuted)", self.shell(f"tail -n +{start} bcon.log"))

            chord = [{"type": "qcode", "data": k} for k in ("ctrl", "shift", "m")]
            self.qmp("input-send-event", events=[
                {"type": "key", "data": {"key": key, "down": True}} for key in chord])
            wait_for("mute press", toggle_events)
            time.sleep(.7)
            self.qmp("input-send-event", events=[
                {"type": "key", "data": {"key": key, "down": False}} for key in reversed(chord)])
            time.sleep(.1)
            self.keys("ctrl+shift+m")
            wait_for("second mute press", lambda: len(toggle_events()) >= 2)
            actions = toggle_events()
            if actions != ["muted", "unmuted"]:
                raise AssertionError(f"notification toggles on hold and tap: {actions}")
            self.keys("ctrl+shift+n")
            self.expect("panel-open", lambda im: im.crop((im.width - 170, 250, im.width - 70, 350)).getbbox() is not None)
            self.keys("ctrl+shift+n")
            self.expect("panel-closed", lambda im: im.crop((im.width - 170, 250, im.width - 70, 350)).getbbox() is None)
            # send-key can still be releasing the panel shortcut on the USB keyboard.
            time.sleep(.25)
            self.pointer(103, 98, "right")
            self.pointer(103, 98, "right", False)
            self.pointer(103, 98, "wheel-up")
            self.pointer(103, 98, "wheel-up", False)
            for code, button in (("ctrl", "left"), ("alt", "right"), ("ctrl", "wheel-up")):
                key = {"type": "qcode", "data": code}
                self.qmp("input-send-event", events=[{"type": "key", "data": {"key": key, "down": True}}])
                time.sleep(.08)
                self.pointer(103, 98, button)
                self.pointer(103, 98, button, False)
                self.qmp("input-send-event", events=[{"type": "key", "data": {"key": key, "down": False}}])
                time.sleep(.08)
            self.shell("sudo modprobe uinput && sudo python3 touchpad.py tap")
            self.keys("up down left right home end pgup pgdn delete f1 f5 tab backspace ctrl+a shift+a")
            self.keys("alt+shift+up alt+shift+down alt+shift+right alt+shift+left ctrl+p")
            self.words("x10", "Xclick")
            for button in ("right", "wheel-up"):
                self.pointer(103, 98, button)
                self.pointer(103, 98, button, False)
            for key, label in [("u", "utfmouse"), ("v", "decimal")]:
                self.key(key)
                self.words(label, label)
                color = (51, 178, 76) if key == "u" else (102, 102, 204)
                def progress_visible(im):
                    # Drivers can round half-integer channels in either direction.
                    area = im.crop((im.width - 320, im.height - 100, im.width, im.height))
                    return sum(n for n, rgb in area.getcolors(32000)
                               if all(abs(a - b) <= 1 for a, b in zip(rgb, color))) >= 400
                self.expect(label + "-progress", progress_visible)
                self.pointer(963, 98, "right")
                self.pointer(963, 98, "right", False)
            self.keys("kp_8 kp_enter")
            expected = ("\033[<2;10;5M\033[<2;10;5m\033[<64;10;5M"
                        "\033[<16;10;5M\033[<16;10;5m\033[<10;10;5M\033[<10;10;5m\033[<80;10;5M"
                        "\033[<0;10;5M\033[<0;10;5m"
                        "\033[A\033[B\033[D\033[C\033[H\033[F\033[5~\033[6~\033[3~\033OP\033[15~\t\x7f\x01A"
                        "\033[1;4A\033[1;4B\033[1;4C\033[1;4D\x10\033[<2;10;5M"
                        'u\033[M"\u0080%\033[M#\u0080%v\033[34;96;5M\033[35;96;5M\033Ox\033OM')
        elif name == "ime-timeout":
            # Stop the guest daemon only after both input contexts are ready.
            before = int(self.shell("grep -c fcitx5.IME.thread.started bcon.log"))
            self.keys("ctrl+shift+ret")
            self.shell(f"timeout 10 sh -c 'until test $(grep -c fcitx5.IME.thread.started bcon.log) "
                       f"-gt {before}; do sleep .1; done'")
            self.shell("pkill -STOP -x fcitx5")
            try:
                self.keys("ctrl+shift+left")
                time.sleep(.4)
                self.keys("a b c ret")
                self.shell("timeout 5 sh -c 'until test -f ime-timeout.received; do sleep .1; done'")
                self.shell("grep -q 'IME focus update timed out' bcon.log")
            finally:
                self.shell("pkill -CONT -x fcitx5")
            self.keys("ctrl+shift+right ctrl+d")
            self.expect("timeout-restored", lambda im: im.crop((512, 100, 513, 600)).getbbox() is None)
            expected = "abc"
        elif name == "split-drag":
            self.keys("ctrl+shift+ret")
            self.expect("drag-shell", lambda im: im.crop((530, 8, 760, 28)).convert("L")
                        .point(lambda v: 255 if v > 100 else 0).histogram()[255] > 300)
            self.keys("p y t h o n 3 spc w o r k e r dot p y spc r e c e i v e r ret")
            self.shell("timeout 10 sh -c 'until test -e receiver.ready; do sleep .1; done'")
            def marker(im, left):
                area = im.crop((8, 8, 508, 68) if left else (516, 8, 1016, 68))
                return has_color(area, (17, 153, 221), 1000)

            self.expect("swap-before", lambda im: marker(im, False))
            # The application keeps modified arrows even with an adjacent pane.
            self.keys("alt+shift+left alt+shift+right alt+shift+up alt+shift+down ctrl+shift+x")
            def prompt(im):
                # The bar of the key table covers the last rows.
                return im.crop((8, 722, 1004, 766)).convert("L").getextrema()[1] > 130

            self.keys("ctrl+shift+p")
            self.expect("swap-prompt", prompt)
            self.key("esc")
            self.expect("swap-cancel", lambda im: not prompt(im) and marker(im, False))
            self.keys("ctrl+shift+p")
            self.key("left")
            self.expect("swap-left", lambda im: marker(im, True) and not marker(im, False))
            # Keep both modifiers pressed between the prefix and direction.
            for code, down in [("ctrl", True), ("shift", True), ("p", True), ("p", False),
                               ("right", True), ("right", False), ("shift", False), ("ctrl", False)]:
                key = {"type": "qcode", "data": code}
                self.qmp("input-send-event", events=[
                    {"type": "key", "data": {"key": key, "down": down}}
                ])
                time.sleep(.04)
            self.expect("swap-back", lambda im: marker(im, False) and not marker(im, True))
            # Both keyboard and mouse navigation must reach the emitting
            # pane without sending Enter or a mouse report to either PTY.
            self.keys("ctrl+shift+left ctrl+shift+n")
            def panel_visible(im):
                return im.crop((850, 100, 970, 300)).getbbox() is not None

            self.expect("notification-target", panel_visible)
            self.key("ret")
            self.expect("notification-accepted", lambda im: not panel_visible(im))
            self.keys("k ctrl+shift+left ctrl+shift+n")
            self.expect("notification-click", panel_visible)
            self.pointer(880, 49, "left")
            self.pointer(880, 49, "left", False)
            self.expect("notification-clicked", lambda im: not panel_visible(im))
            self.keys("m")
            self.keys("ctrl+shift+left a")
            self.shell("timeout 10 sh -c 'until test -e split-drag.focused; do sleep .1; done'")
            self.pointer(103, 98)
            self.pointer(103, 98, "left")
            self.keys("ctrl+shift+right b")
            self.shell("timeout 10 sh -c 'until test -e receiver.focused; do sleep .1; done'")
            self.pointer(103, 98, "left", False)
            # Scroll over the left receiver without changing keyboard focus.
            self.pointer(103, 98, "wheel-up")
            self.pointer(103, 98, "wheel-up", False)
            self.keys("x ret")
            self.shell("timeout 10 sh -c 'until test -e receiver.received; do sleep .1; done'")
            received = self.shell("cat receiver.received")
            self.key("ctrl", "d")
            self.expect("drag-restored", lambda im: self.font.find(im, "events")
                        and im.crop((512, 100, 513, 600)).getbbox() is None)
            if received != "\033[1;4D\033[1;4C\033[1;4A\033[1;4B\x18kmbx":
                raise AssertionError(f"Unexpected mouse report in new pane: {received!r}")
            expected = "a\033[<0;10;5M\033[<0;10;5m\033[<64;10;5M"
        elif name == "geometry":
            self.expect(name, geometry)
        elif name == "scroll-cache":
            def shifted(i):
                self.shell(f"touch shift-{i}")
                self.expect(f"shift-{i}", lambda im: self.font.plain_prefix(im, f"row{i}", 36))

            def allocations():
                return int(self.shell("grep -c 'FBO created:' bcon.log || true"))

            self.expect(name, lambda im: self.font.plain_prefix(im, "row36", 36))
            for i in range(37, 40):
                shifted(i)
            before = self.frame("before-idle")
            count = allocations()
            if count < 2:
                raise AssertionError("scroll did not allocate a spare framebuffer")
            wait_for("idle scroll release", lambda: self.shell(
                "grep -F 'Released idle scroll framebuffer' bcon.log || true"), 40)
            if ImageChops.difference(before, self.frame("after-idle")).getbbox():
                raise AssertionError("idle release changed the visible frame")
            shifted(40)
            if allocations() != count + 1:
                raise AssertionError("scroll did not recreate exactly one framebuffer")
            resumed = self.frame("resumed")
            self.shell("touch repaint-scroll && timeout 5 sh -c 'until test -e repaint-scroll.done; do sleep .02; done'")
            time.sleep(.2)
            if ImageChops.difference(resumed, self.frame("scroll-repaint")).getbbox():
                raise AssertionError("resumed scroll differs from full redraw")
        elif name == "row-damage":
            self.words(name, "line")
            for n, row in enumerate((16, 16, 16, 16, 2, 29, 28, 28)):
                self.shell(f"touch edit-{n}")
                self.expect(f"edit-{n}", lambda im: self.font.plain_prefix(im, f"edit{n}", row))
            partial = self.frame("edited")
            self.shell("touch repaint && timeout 5 sh -c 'until test -e repaint.done; do sleep .02; done'")
            time.sleep(.2)
            if ImageChops.difference(partial, self.frame("repaint")).getbbox():
                raise AssertionError("partial text update differs from full redraw")
            for n in range(8):
                self.shell(f"touch prompt-{n}")
                self.expect(f"prompt-{n}", lambda im: self.font.find(im, "prompt", [2]) == (0, 2)
                            and self.font.digit_at(im.convert("L"), 6, 2) == str(n))
            prompt = self.frame("prompt-edited")
            self.shell("touch prompt-repaint && timeout 5 sh -c 'until test -e prompt-repaint.done; do sleep .02; done'")
            time.sleep(.2)
            if ImageChops.difference(prompt, self.frame("prompt-repaint")).getbbox():
                raise AssertionError("sparse prompt update differs from full redraw")
        elif name == "wide-cursor":
            def block(im, left=28):
                # Both halves must show the gray block and white glyph ink.
                for x in (left, left + 10):
                    pixels = im.crop((x, 8, x + 10, 28)).convert("L").histogram()
                    if sum(pixels[120:137]) < 70 or sum(pixels[220:]) < 10:
                        return False
                return True

            def wide_edits(im):
                # Inserting inside a wide character leaves three blank cells.
                # Deleting its head leaves one after the tail shifts left.
                return all(im.crop(box).getcolors(1) == [(area, (17, 153, 221))]
                           for box, area in [((8, 28, 38, 48), 600), ((8, 48, 18, 68), 200)])

            self.expect(name, lambda im: block(im) and wide_edits(im)
                        and self.font.find(im, "after", [3]) == (4, 3)
                        and self.font.find(im, "tabs", [4]) == (8, 4))
            self.shell("touch move-cursor")
            wait_for("terminal width", lambda: self.shell("cat wide-columns 2>/dev/null || true"))
            margin = 8 + (int(self.shell("cat wide-columns")) - 2) * 10
            self.expect(name + "-pending", lambda im: block(im, margin) and not block(im))
            self.shell("touch leave-margin")
            self.expect(name + "-restored", lambda im: not block(im) and not block(im, margin)
                        and wide_edits(im) and self.font.find(im, "日本語", [0]) == (0, 0)
                        and im.crop((28, 8, 48, 28)) == im.crop((margin, 8, margin + 20, 28)))
        elif name == "history":
            def live(im):
                return (self.font.numbered_rows(im, 11963)
                        and self.font.find(im, "日本語", [36]) == (6, 36)
                        and self.font.find(im, "finished", [36]) == (13, 36))

            self.expect(name, live)
            self.pointer(450, 200, "wheel-up")
            self.pointer(450, 200, "wheel-up", False)
            self.expect(name + "-up", lambda im: self.font.numbered_rows(im, 11960))
            self.shell("touch history.track && timeout 5 sh -c 'until test -e history.tracking; do sleep .02; done'")
            # Row 2 is history, row 5 is live row 2. Drag back into history
            # and release at the last live position, then scroll locally.
            self.pointer(103, 38, "right")
            self.pointer(103, 38, "right", False)
            self.pointer(103, 98, "right")
            self.pointer(103, 38, "right", False)
            expected = "\033[<2;10;2M\033[<2;10;2m"
            self.pointer(450, 200, "wheel-down")
            self.pointer(450, 200, "wheel-down", False)
            self.expect(name + "-down", live)
            self.keys("ctrl+shift+pgup")
            self.expect(name + "-mark", lambda im: self.font.numbered_rows(im, 11920))
            self.keys("ctrl+shift+pgdn")
            self.expect(name + "-live", live)
        elif name in ("wheel", "touchpad"):
            self.words(name, "bottom")
            if name == "wheel":
                self.pointer(150, 120, "wheel-up")
                self.pointer(150, 120, "wheel-up", False)
            else:
                before = self.frame()
                self.shell("sudo modprobe uinput && (sudo timeout 60 python3 touchpad.py partial "
                           ">pad.log 2>&1 </dev/null &) && "
                           "timeout 8 sh -c 'until test -f partial-touch; do sleep .02; done'")

                def partial(frame):
                    # Both the repeating rows and the bottom row must move by
                    # the same non-integral number of cells, within the grid.
                    for dy in range(1, 20):
                        if (frame.crop((8, 8+dy, 65, 748)).tobytes()
                                == before.crop((8, 8, 65, 748-dy)).tobytes()
                                and frame.crop((8, 748, 65, 768)).tobytes()
                                == before.crop((8, 748, 65, 768)).tobytes()):
                            return True
                    return False

                self.expect("touchpad-partial", partial)
                self.shell("touch continue-touch")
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
            # Hold the button across a frame. Releasing a single-cell
            # selection must clear it even with no PTY output or motion.
            # Software cursors appear in the screenshot. Compare the
            # concealed X with a selected blank at the same cursor offset.
            self.pointer(173, 18, "left")
            blank = (168, 8, 178, 28)
            self.expect("mouse-blank", lambda im: im.getpixel((168, 8)) != (0, 0, 0))
            selected = self.frame().crop(blank).tobytes()
            self.pointer(173, 18, "left", False)
            self.pointer(213, 18)
            cell = (208, 8, 218, 28)
            idle = self.frame().crop(cell).tobytes()
            self.pointer(213, 18, "left")
            # Selecting a concealed X (SGR 8) must tint the whole cell
            # uniformly, with no visible trace of the glyph.
            self.expect("mouse-press", lambda im: im.crop(cell).tobytes() != idle
                        and im.crop(cell).tobytes() == selected)
            self.pointer(213, 18, "left", False)
            self.expect("mouse-release", lambda im: im.crop(cell).tobytes() == idle)
            self.pointer(11, 15, "left")
            self.pointer(50, 15)
            self.pointer(83, 15)
            self.frame("mouse-select")
            self.pointer(83, 15, "left", False)
            self.pointer(110, 38, "middle")
            self.pointer(110, 38, "middle", False)
            # Start on the second cell of 日 and include the following Z.
            self.pointer(243, 15, "left")
            self.pointer(253, 15)
            self.pointer(253, 15, "left", False)
            self.pointer(110, 38)
            self.expect("mouse-wide-selected", lambda im: im.getpixel((228, 8)) != (0, 0, 0)
                        and im.getpixel((228, 8)) == im.getpixel((248, 8))
                        and im.getpixel((218, 8)) == (0, 0, 0))
            self.pointer(110, 38, "middle")
            self.pointer(110, 38, "middle", False)
            self.frame("mouse-wide")
            expected = "dragtext日Z"
        elif name == "alternate":
            self.expect(name, lambda im: has_color(im, (237, 91, 63), 1000))
        elif name == "kitty-shm":
            self.expect(name, lambda im: image_bars(im, "kitty"))
            samples = sorted(map(int, self.shell("cat file-replies-ns").split()))
            assert len(samples) == 32
            (self.artifacts / "file-replies-ns.txt").write_text(" ".join(map(str, samples)))
            print("Kitty file reply ms p50/p95", samples[15] / 1e6, samples[30] / 1e6, flush=True)
            start = int(self.shell("wc -l < bcon.log")) + 1
            self.key("ret")
            self.expect("kitty-shm-recovered", lambda im: bars(im.crop((8, 8, 40, 32)),
                        reverse=True, minimum=350))
            self.shell(f"tail -n +{start} bcon.log | grep -q 'shm_open failed:'")
        elif name in ("sixel", "kitty"):
            self.expect(name, lambda im: image_bars(im, name))
        elif name == "sized-text":
            def ink(im, col):
                x = 8 + col * 10
                return im.crop((x, 8, x + 10, 28)).getbbox() is not None
            self.expect(name, lambda im: [ink(im, c) for c in range(7)] ==
                        [True, True, False, True, False, False, True])
            self.expect("fbterm-colors", lambda im: im.getpixel((11, 52)) == (17, 170, 204)
                        and im.getpixel((33, 56)) == (238, 51, 85))
            self.pointer(10, 36, "left")
            self.pointer(54, 36)
            self.pointer(54, 36, "left", False)
            self.pointer(90, 65)
            self.expect("selection-colors", lambda im: im.getpixel((11, 32)) == (17, 34, 51)
                        and im.getpixel((33, 36)) == (255, 0, 0))
        elif name == "path-paste":
            self.words(name, "Path")
            self.keys("ctrl+shift+e spc ctrl+shift+b ctrl+shift+v")
            expected = "one two /tmp/a=b;c"
        elif name == "word-search":
            self.words(name, "cats")
            self.keys("ctrl+shift+f c a t ctrl+w ret")
            # Only the standalone word is highlighted, even after navigation.
            def one_word(im):
                return (im.getpixel((8, 8))[0] > 100 and all(
                    im.getpixel((x, 8)) == (0, 0, 0) for x in (48, 108, 148)))
            self.expect("one-word", one_word)
            self.key("n")
            self.expect("one-word-cycle", one_word)
            self.keys("esc ctrl+shift+spc slash c a t s x ret")
            self.expect("copy-search-miss", lambda im: self.font.find(
                im.crop((0, im.height - 32, im.width, im.height)), "catsx", [0]) == (1, 0))
            self.keys("backspace ret")
            self.expect("copy-search-hit", lambda im: im.getpixel((48, 8))[0] > 100)
            self.keys("esc ctrl+shift+spc v shift+5 y ctrl+shift+v shift+5")
            self.keys("ctrl+shift+spc j 0 w w b v l l y ctrl+shift+v")
            expected = "(a(b)c)%日本語"
        elif name == "url-copy":
            self.words(name, "Label")
            # copy_url is the 1.x name of hints. The newest line has the first label.
            marks = lambda im: has_color(im, (255, 204, 51), 500)
            self.key("ctrl", "shift", "g")
            self.expect("url-labels", marks)
            self.key("esc")
            self.words("url-cancel", "Label")
            self.keys("ctrl+shift+g a ctrl+shift+v")
            self.expect("url-first-copy", lambda im: not marks(im))
            self.key("ctrl", "shift", "g")
            self.expect("url-reopen", marks)
            for down in (True, False):
                self.pointer(450, 400, "wheel-down", down)
            # There are ten different links, also after the first paste.
            self.keys("q ctrl+shift+v")
            expected = "https://example.org/10https://example.org/target"
        elif name in ("link", "eza-link", "clipboard"):
            self.expect(name, lambda im: not has_color(im, (53, 184, 104), 1000)
                        and im.crop((0, 0, 180, 30)).convert("L").getextrema()[1] > 120)
            if name == "eza-link":
                self.words(name, "eza-target.txt")
                self.click_link(self.frame("before-eza-click"))
                output = self.shell("eza --hyperlink eza-target.txt")
                expected = re.search(r"8;[^;]*;(file://[^\x07\x1b]+)", output)[1]
            elif name == "link":
                self.click_link(self.frame("before-click"))
                output = self.shell("ls --hyperlink=always link-target.txt")
                expected = re.search(r"8;;(file://[^\x07\x1b]+)", output)[1]
            else:
                expected = "bcon-52"
                # First paste goes only into search. Only the second paste
                # may reach the worker, including when IME dispatch is async.
                self.keys("ctrl+shift+f ctrl+shift+v")
                self.expect("search-paste", lambda im: self.font.find(
                    im.crop((0, im.height - 32, im.width, im.height)), expected, [0]))
                self.key("esc")
                self.expect("search-dismiss", lambda im:
                            im.crop((8, im.height - 24, 88, im.height - 4)).getbbox() is None)
            self.key("ctrl", "shift", "v")
        elif name in ("bash", "zsh"):
            self.words(name, "shell")
            self.keys("e c h o spc")
            self.compose(name, (18, 0))
            self.key("ret")
            self.expect(name+"-echo", lambda im: self.font.find(im, "日本語", [1]) == (0, 1))
            self.keys("ctrl+shift+o")
            for key in "false":
                self.key(key)
            self.key("ret")
            markers = r"prompt started.*prompt ended.*command execution started.*exit_code=Some\(1\)"
            wait_for("OSC 133 A/B/C/D", lambda: re.search(
                markers, self.shell(f"tail -n +{start} bcon.log"), re.S), 8)
            self.keys("s e q spc 6 0 ret")
            self.expect(name+"-live", lambda im: self.font.find(im, "shell", [36]))
            self.keys("ctrl+shift+pgup")
            self.expect(name+"-previous", lambda im: self.font.find(im, "seq", [0]))
            self.keys("ctrl+shift+pgdn")
            self.expect(name+"-next", lambda im: self.font.find(im, "shell", [36]))
            for key in "exit 0":
                if key == " ":
                    key = "spc"
                self.key(key)
            self.key("ret")
            self.shell(f"timeout 5 sh -c 'until test -e {name}.paste; do sleep .1; done'")
            self.key("ctrl", "shift", "v")
            expected = "日本語"
        elif name == "tmux-panes":
            self.words(name, "west", "east")
            self.keys("ctrl+b left a b c")
            self.expect("tmux-west", lambda im: self.font.find(im, "abc", [1]) == (0, 1))
            self.keys("ctrl+b right x y z")
            self.expect("tmux-east", lambda im: self.font.find(im, "xyz", [1]) == (51, 1)
                        and im.crop((512, 48, 514, 708)).convert("L").getextrema()[0] > 60)
            self.keys("ret ctrl+d")
            self.expect("tmux-close", lambda im: self.font.find(im, "abc", [1]) == (0, 1)
                        and im.crop((500, 8, 1008, 708)).getbbox() is None)
            self.keys("ret ctrl+d")
        elif name in ("fetch-logo", "fetch-kitty"):
            self.expect(name, lambda im: image_bars(im, name)
                        and self.font.find(im, "Debian"))
        elif name in ("tmux", "nvim52"):
            self.expect(name, visible_text)
            self.key("ctrl", "shift", "v")
            expected = "tmux52" if name == "tmux" else "nvim52"
        elif name == "unicode":
            self.expect(name, lambda im: self.font.find(im, "日本語", [0]) == (0, 0)
                        and unicode_glyphs(im) and self.font.find(im, "X", [2]) == (9, 2)
                        and self.font.find(im, "X", [3]) == (3, 3))
        elif name == "split-load":
            self.words(name, "leftpane")
            self.keys("ctrl+shift+ret")
            self.expect("split-shell", lambda im: im.crop((530, 8, 760, 28)).convert("L")
                        .point(lambda v: 255 if v > 100 else 0).histogram()[255] > 300)
            self.keys("p y t h o n 3 spc w o r k e r dot p y spc l o a d ret")
            busy = lambda im: im.crop((530, 60, 940, 690)).convert("L").histogram()
            self.expect("split-busy", lambda im: sum(busy(im)[120:]) > 5000)
            self.pointer(60, 18, "left")
            self.pointer(60, 18, "left", False)
            self.keys("a b c")
            self.expect("split-left", lambda im: self.font.find(im, "abc", range(3))
                        and sum(busy(im)[120:]) > 5000)
            self.keys("ctrl+shift+right ctrl+c")
            self.shell("timeout 10 sh -c 'until grep -q fcitx5.IME.thread.started bcon.log; do sleep .1; done'")
            self.expect("split-stop", lambda im: sum(busy(im)[120:]) < 100)
            self.keys("ctrl+shift+left ctrl+shift+f l e f t ret")

            def highlighted(im):
                # The current match is orange. Check all four matched cells.
                for x in range(8, 48, 10):
                    colors = im.crop((x, 8, x + 10, 28)).getcolors(200)
                    if sum(n for n, (r, g, b) in colors if r > g + 25 and g > b + 25) <= 50:
                        return False
                return True

            self.expect("split-search", highlighted)
            self.keys("esc ctrl+shift+right")
            self.expect("split-clear", lambda im: not highlighted(im)
                        and self.font.find(im, "leftpane", [0]) == (0, 0)
                        # Wait for focus to reach the worker cursor on the right.
                        and im.getpixel((1002, 738))[0] > 80)
            self.keys("ctrl+spc n i h o n g o")
            # Mozc updates predictions after the preedit. A partial list
            # can already contain enough ink to pass a brightness threshold.
            def full_candidates(im, min_width, min_height):
                # Earlier conversions affect how many rows Mozc suggests.
                # The completed popup is aligned with the right and bottom
                # edges regardless of whether it has two or three predictions.
                box = im.crop((513, 350, 1024, 728)).getbbox()
                if not box:
                    return False
                left, top, right, bottom = box
                return (right == 511 and bottom == 378 and right - left >= min_width
                        and bottom - top >= min_height and (bottom - top - min_height) % 24 == 0
                        and im.crop((8, 350, 511, 748)).getbbox() is None)

            # The right pane's cell grid starts one pixel left of the
            # unsplit grid. Align its last nine columns with the calibration.
            self.expect("split-preedit", lambda im: full_candidates(im, 126, 60)
                        and self.font.find(im.crop((909, 0, 1024, 768)), "にほんご", [36]) == (0, 36))
            self.keys("spc spc")
            self.expect("split-candidates", lambda im: full_candidates(im, 126, 248))
            self.keys("esc esc n i h o n g o spc ret ctrl+spc ret")
            self.shell("timeout 10 sh -c 'until test -s split-input; do sleep .1; done'")
            if self.shell("cat split-input") != "日本語":
                raise AssertionError("IME commit reached the wrong pane or had unexpected text")
            self.key("ctrl", "d")
            self.words("split-restored", "leftpane", "abc")
            expected = "abc"
        elif name == "ime-bottom":
            self.keys("ctrl+spc n i h o n g o")
            self.expect("bottom-preedit", lambda im: self.font.find(im, "にほんご", [36]) == (91, 36))
            self.key("spc")
            self.expect("bottom-conversion", lambda im: self.font.find(im, "日本語", [36]) == (93, 36))
            self.key("spc")
            self.expect("bottom-candidates", lambda im: im.crop((700, 440, 1024, 728)).convert("L")
                        .point(lambda v: 255 if v > 20 else 0).histogram()[255] > 2500)
            self.keys("esc esc ctrl+spc")
            before = int(self.shell("grep -c fcitx5.IME.thread.started bcon.log"))
            # Reflowing a full history in a debug build can take longer than
            # the guest keyboard queue can buffer a burst of zoom shortcuts.
            def zoom_count():
                return int(self.shell("grep -c 'LCD font resize complete' bcon.log || true"))

            start = zoom_count()
            for step in range(1, 29):
                self.key("ctrl", "equal")
                wait_for(f"font resize {step}", lambda: zoom_count() >= start + step, 15)
            self.keys("ctrl+shift+f")
            self.shell(f"timeout 20 sh -c 'until test $(grep -c fcitx5.IME.thread.started bcon.log) "
                       f"-gt {before}; do sleep .1; done'")
            self.expect("large-search", lambda im: im.getpixel((900, 700))[2] > 40)
            self.keys("ctrl+spc n i h o n g o spc spc")
            def blue(im, y1, y2):
                return sum(n for n, (r, g, b) in im.crop((0, y1, im.width, y2)).getcolors(1000000)
                           if b > g + 30 and g > r + 20) > 30000
            self.expect("large-first", lambda im: blue(im, 0, 300))
            self.keys("down down down down down down down")
            self.expect("large-last", lambda im: blue(im, 400, 660)
                        and not blue(im, 670, 768) and im.getpixel((900, 700))[2] in range(45, 55))
            self.keys("esc esc ctrl+spc esc ctrl+0")
            expected = ""
        elif name == "ime-flag":
            # Mozc offers national flags on the second page of the reading
            # for "flag". Each flag is a pair of regional indicators.
            self.keys("ctrl+spc k o k k i spc spc pgdn")
            self.expect("ime-flag-page", lambda im: flag_candidates(im, False))
            self.keys("down down")
            self.expect("ime-flag-selected", lambda im: flag_candidates(im, True))
            self.keys("ret ctrl+spc")
            self.expect("ime-flag-committed", lambda im: im.crop((78, 30, 312, 276)).getbbox() is None)
            expected = "🇯🇵"
        elif name == "ime-edge":
            # The worker is at column 99 of 100. Reserve one cell for the caret.
            self.keys("ctrl+spc n i h o n g o")
            self.expect("edge-preedit", lambda im: self.font.find(im, "にほんご", [0]) == (91, 0))
            self.key("spc")
            self.expect("edge-conversion", lambda im: self.font.find(im, "日本語", [0]) == (93, 0))
            self.keys("ret ctrl+spc")
            expected = "日本語"
        elif name in ("ime-search", "ime-search-timeout"):
            before = int(self.shell("grep -c fcitx5.IME.thread.started bcon.log"))
            self.keys("ctrl+shift+f")
            self.shell(f"timeout 10 sh -c 'until test $(grep -c fcitx5.IME.thread.started bcon.log) "
                       f"-gt {before}; do sleep .1; done'")

            def bar(im, word):
                strip = im.crop((0, im.height - 32, im.width, im.height))
                return self.font.find(strip, word, [0]) == (1, 0)

            if name == "ime-search-timeout":
                # Confirm that fallback keys stay with the search that sent
                # them, even if Fcitx stops replying to ProcessKeyEvent.
                time.sleep(.5)
                self.shell("pkill -STOP -x fcitx5")
                try:
                    self.keys("a b c")
                    self.expect("search-fallback", lambda im: bar(im, "abc"))
                    self.shell("grep -q 'fcitx5 did not answer' bcon.log")
                finally:
                    self.shell("pkill -CONT -x fcitx5")
            else:
                self.keys("ctrl+spc n i h o n g o")
                self.expect("search-preedit", lambda im: bar(im, "にほんご"))
                self.key("spc")
                self.expect("search-convert", lambda im: bar(im, "日本語"))
                self.keys("ret ctrl+spc ret")
                self.expect("search-match", lambda im: sum(
                    n for n, (r, g, b) in im.crop((8, 8, 68, 28)).getcolors(1200)
                    if r > g + 25 and g > b + 25) > 100)
                submitted = self.frame().crop((8, 740, 78, 768))
            self.key("esc")
            self.expect("search-exit", lambda im: im.crop((8, im.height - 24, 88, im.height - 4)).getbbox() is None)
            if name == "ime-search":
                self.keys("ctrl+shift+f up")
                self.expect("search-recall", lambda im: im.crop((8, 740, 78, 768)) == submitted)
                self.keys("down ctrl+i ctrl+r b u i l d dot dot ret")
                self.expect("search-pattern", lambda im: sum(
                    n for n, (r, g, b) in im.crop((98, 8, 168, 28)).getcolors(1400)
                    if r > g + 25 and g > b + 25) > 300)
                self.key("esc")
                # The 26-pixel tab strip must leave room for bottom overlays.
                self.keys("ctrl+shift+t")
                self.expect("tabs-ready", lambda im: im.getpixel((140, 767))[:3] == (102, 153, 255))
                self.shell(r"""printf '\007' > "$(cat search-tty)" """)
                self.expect("tabs-bell", lambda im: im.getpixel((20, 767))[:3] in ((255, 178, 51), (255, 179, 51))
                            and im.getpixel((140, 767))[:3] == (102, 153, 255))
                self.keys("ctrl+shift+f a b c")
                self.expect("tabs-search", lambda im: bar(im.crop((0, 0, 1024, 742)), "abc"))
                self.keys("ctrl+spc n i h o n g o")
                self.expect("tabs-preedit", lambda im: self.font.find(im.crop((0, 710, 1024, 742)), "にほんご", [0]) == (4, 0))
                self.keys("spc spc")
                self.expect("tabs-candidates", lambda im: im.crop((30, 490, 150, 700)).convert("L")
                            .point(lambda v: 255 if v > 80 else 0).histogram()[255] > 500)
                self.keys("esc esc ctrl+spc esc ctrl+shift+spc")
                self.expect("tabs-copy", lambda im: im.crop((8, 718, 78, 738)).convert("L").getextrema()[1] > 180)
                self.keys("esc ctrl+shift+n")
                self.expect("tabs-notifications", lambda im: im.crop((776, 718, 1000, 738)).convert("L").getextrema()[1] > 100)
                self.keys("esc ctrl+shift+q")
            self.key("a")
            expected = "a"
        elif name == "ime":
            self.keys("ctrl+spc n i h o n g o")
            self.expect("ime-before-cancel", lambda im: self.font.find(im, "にほんご", [0]) == (7, 0))
            self.keys("esc ctrl+spc")
            self.expect("ime-cancel", lambda im: im.crop((88, 8, 158, 28)).convert("L").getextrema()[1] < 40)
            # Move between two conversion segments, then cancel. The final
            # committed line must contain only the subsequent short phrase.
            self.keys("ctrl+spc " + " ".join("watashihanihongowohanashimasu") + " spc")
            self.expect("ime-segment-first", lambda im: segment_highlight(im, False))
            self.key("right")
            self.expect("ime-segment-next", lambda im: segment_highlight(im, True))
            self.key("left")
            self.expect("ime-segment-back", lambda im: segment_highlight(im, False))
            self.keys("esc esc ctrl+spc")
            # The guest dictionary offers a red apple after the four text forms.
            self.keys("ctrl+spc r i n g o spc spc spc spc spc")
            self.expect("ime-emoji", apple_candidates)
            self.keys("esc esc ctrl+spc")
            self.compose(name, (7, 0))
            expected = "日本語"
        elif name in EDITORS:
            self.editor(name)
        elif name in TUI:
            self.interactive(name)
        elif name in OUTPUT:
            if name in ("chafa", "timg"):
                self.expect(name, lambda im: image_bars(im, name))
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
                # Complete OSC 8 pairs bypass parser tracing. Check the pasted URI below.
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
        if name not in EDITORS and name not in TUI and name not in ("bash", "zsh", "tmux-panes", "ime-timeout", "key-modes", "drag-history", "copy-history", "paste-bytes", "paste-confirm"):
            self.key("ret")
        if name == "kitty":
            self.expect("kitty-overwrite", lambda im: image_bars(im, "kitty")
                        and self.font.find(im, "updated", [4]))
            self.key("ret")
            self.expect("kitty-removed", lambda im: self.font.find(im, "retained")
                        and not has_color(im, (255, 0, 0), 1)
                        and not has_color(im, (0, 0, 255), 1))
            self.key("ret")
            def bands(im, first):
                fixed = [(255, 0, 0), (0, 255, 0), (0, 0, 255)]
                return all(im.getpixel((x, y + i * 20)) == color
                           for x, y, colors in [(13, 38, first), (53, 78, fixed)]
                           for i, color in enumerate(colors))

            black = (0, 0, 0)
            self.expect("kitty-up", lambda im: bands(im, [(0, 255, 0), (0, 0, 255), black, black]))
            self.key("ret")
            self.expect("kitty-down", lambda im: bands(im, [black, black, black, (0, 255, 0)]))
            self.key("ret")
            self.expect("kitty-virtual", lambda im: image_bars(im, "kitty", kitty_size=(60, 40)))
            self.key("ret")
            red, green = (255, 0, 0), (0, 255, 0)
            def anchored(im, row):
                y = 8 + row * 20
                return (im.crop((8, y, 68, y + 40)).getcolors(1) == [(2400, red)]
                        and self.font.find(im, "anchor", [row]))

            self.expect("kitty-stay", lambda im: anchored(im, 3))
            self.key("ret")
            self.expect("kitty-stay-scrolled", lambda im: anchored(im, 1)
                        and im.crop((8, 68, 68, 108)).getbbox() is None)
            self.key("ret")
            self.expect("kitty-base", lambda im: im.crop((8, 8, 68, 48)).getcolors(1) == [(2400, red)])
            self.key("ret")
            expected_patch = Image.new("RGB", (60, 40), red)
            expected_patch.paste(green, (10, 10, 30, 22))
            # Linear filtering can mix adjacent texels on the two edges.
            self.expect("kitty-patch", lambda im: all(
                high <= 32 for _, high in ImageChops.difference(
                    im.crop((8, 8, 68, 48)), expected_patch).getextrema()))
            self.key("ret")
            expected_patch.paste((0, 0, 255), (8, 6, 16, 11))
            expected_patch.paste((0, 0, 255), (34, 20, 42, 25))
            self.expect("kitty-pair", lambda im: all(
                high <= 32 for _, high in ImageChops.difference(
                    im.crop((8, 8, 68, 48)), expected_patch).getextrema()))
            self.key("ret")
            self.expect("kitty-promoted", lambda im: im.crop((8, 8, 68, 48)).getcolors(1) == [(2400, (0, 0, 255))])
            self.key("ret")
            self.expect("kitty-crop", lambda im: im.crop((8, 8, 68, 48)).getcolors(1) == [(2400, green)])
            self.key("ret")
            self.expect("kitty-crop-reveal", lambda im: im.crop((8, 8, 68, 48)).getcolors(1) == [(2400, (0, 0, 255))])
            self.key("ret")
            self.expect("kitty-reduced", lambda im: all(
                62 <= low <= high <= 66 for low, high in im.crop((8, 8, 68, 28)).getextrema()))
            self.key("ret")
            self.expect("kitty-reduced-alpha", lambda im: all(
                high <= 2 for _, high in ImageChops.difference(
                    im.crop((8, 8, 68, 28)), Image.new("RGB", (60, 20), (128, 0, 0))).getextrema()))
            self.key("ret")
            for axis, color in (("x", (128, 128, 128)), ("y", (0, 128, 0)), ("both", (0, 0, 128))):
                target = Image.new("RGB", (60, 20), color)
                self.expect("kitty-filter-" + axis, lambda im: all(
                    high <= 2 for _, high in ImageChops.difference(im.crop((8, 8, 68, 28)), target).getextrema()))
                self.key("ret")
            self.expect("kitty-offset", lambda im: self.font.find(im, "offset")
                        and im.crop((8, 8, 68, 28)).getbbox() is None)
            self.key("ret")
            self.expect("kitty-strip", lambda im: self.font.find(im, "strip")
                        and im.crop((8, 8, 68, 15)).getcolors(1) == [(420, red)]
                        and im.getpixel((8, 15)) == black)
            self.key("ret")
            area = (8, 8, 608, 308)
            self.expect("kitty-large", lambda im: im.crop(area).getcolors(1) == [(180000, red)])
            self.key("ret")
            expected_large = Image.new("RGB", (600, 300), red)
            expected_large.paste(green, (0, 0, 20, 20))
            expected_large.paste((0, 0, 255), (580, 280, 600, 300))
            self.expect("kitty-corners", lambda im: all(
                high <= 32 for _, high in ImageChops.difference(
                    im.crop(area), expected_large).getextrema()))
            self.key("ret")
            layers = (8, 8, 68, 48)
            blended = Image.new("RGB", (60, 40), (127, 0, 128))
            self.expect("kitty-layer-blend", lambda im: all(
                high <= 1 for _, high in ImageChops.difference(im.crop(layers), blended).getextrema()))
            self.key("ret")
            self.expect("kitty-layer-reveal", lambda im: im.crop(layers).getcolors(1) == [(2400, red)])
            self.key("ret")
        if name == "sixel":
            self.expect("sixel-retained", lambda im: image_bars(im, "sixel")
                        and self.font.find(im, "retained", [4]))
            self.key("ret")
            self.expect("sixel-palette", lambda im: self.font.find(im, "palette", [3])
                        and all(im.crop((8, y, 28, y + 6)).getcolors(1) == [(120, color)]
                                for y, color in [(8, (255, 0, 0)), (28, (255, 0, 0)), (48, (0, 0, 0))]))
            self.key("ret")
            red, green, blue, blank = (255, 0, 0), (0, 255, 0), (0, 0, 255), (0, 0, 0)
            for stage, colors in (("inserted", [red, blank, green, blue]), ("deleted", [red, blue, blank, blank])):
                self.expect("sixel-" + stage, lambda im: self.font.find(im, stage, [2])
                            and [im.getpixel((x, 10)) for x in (13, 23, 33, 43)] == colors)
                self.key("ret")
            # Wait for the first frame before sending VS16. Only the
            # rightmost ten pixels of the original red strip should survive.
            self.expect("sixel-narrow", lambda im: im.crop((18, 8, 38, 14)).getcolors(1) == [(120, red)])
            self.shell("touch sixel-widen")
            self.expect("sixel-wide", lambda im: self.font.find(im, "widened", [2])
                        and im.crop((28, 8, 38, 14)).getcolors(1) == [(60, red)]
                        and im.crop((18, 8, 28, 14)).getcolors(1) != [(60, red)])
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
        if name == "paste-confirm":
            self.confirm_paste(False)
        self.ready(name + "-after")
        if name in TUI or name in EDITORS or name in ("chafa", "timg", "kitty", "kitty-shm", "sixel", "fetch-logo", "fetch-kitty", "tmux-panes"):
            # Exclude the status strip and mouse pointer at the upper left.
            self.expect(name + "-after", lambda im: im.crop((320, 8, 1008, 748)).getbbox() is None
                        and im.crop((8, 160, 320, 748)).getbbox() is None)
        self.health()


def visible_text(image):
    # A steady block cursor alone occupies 200 pixels.
    return not has_color(image, (53, 184, 104), 1000) and sum(image.convert("L").histogram()[80:]) > 270


def flag_candidates(image, japan):
    def flag(x, y, japanese):
        colors = image.crop((x, y, x + 20, y + 20)).getcolors(400)
        red = sum(n for n, (r, g, b) in colors if r > 145 and g < 90 and b < 120)
        white = sum(n for n, rgb in colors if min(rgb) > 220)
        blue = sum(n for n, (r, g, b) in colors if r < 60 and b > r + 65 and g < 90)
        return red > 10 and (white > 60 and blue == 0 if japanese else blue > 15)

    return flag(78, 8, japan) and flag(126, 36, False) and flag(126, 84, True)


def apple_candidates(image):
    # Check the inline selection and both candidate rows. The text atlas
    # alone can leave empty boxes in the list even when preedit looks right.
    def ink(x, y, matches):
        colors = image.crop((x, y, x + 20, y + 20)).getcolors(400)
        return sum(count for count, rgb in colors if matches(*rgb))

    def red(r, g, b):
        return r > 190 and g < 100 and b < 90

    return (ink(78, 8, red) > 100 and ink(126, 132, red) > 100
            and ink(126, 156, lambda r, g, b: g > 150 and g > r + 25 and b < 100) > 100)


def segment_highlight(image, second):
    # The first two segments occupy four and eight cells after "Mozc > ".
    # Check the entire second segment and the start of the unselected third.
    def highlighted(x):
        return sum(image.crop((x, 8, x + 40, 28)).convert("L").histogram()[120:]) > 480

    return [highlighted(x) for x in (78, 118, 158, 198)] == [not second, second, second, False]


def unicode_glyphs(image):
    def pixels(x, match):
        region = image.crop((x, 28, x+20, 48))
        return sum(n for n, rgb in region.getcolors(400) if match(*rgb))

    # Precomposed and decomposed voiced kana must match each other,
    # differ from the unvoiced base and have visible ink.
    kana = [image.crop((x, 48, x + 20, 68)) for x in (8, 38, 68)]
    if not (kana[0] == kana[1] and kana[1] != kana[2] and all(k.getbbox() for k in kana)):
        return False
    # Marks with no NFC equivalent must survive shaping and stay in the cell.
    def cell(col, row):
        x, y = 8 + col * 10, 8 + row * 20
        return image.crop((x, y, x + 10, y + 20))
    plain, above, below, repeated = (cell(col, 4) for col in (0, 2, 4, 6))
    if plain != repeated or above == plain or below == plain or above == below:
        return False
    # An unsupported variation selector must leave the following space blank.
    if cell(2, 5) != cell(7, 5) or cell(7, 5) != cell(10, 5):
        return False
    # Noto Sans CJK JP in this guest maps 葛 + VS17 to a different form.
    if image.crop((8, 108, 28, 128)) == image.crop((58, 108, 78, 128)):
        return False
    if cell(3, 5) != cell(8, 5):
        return False
    # Braille corner dots and equal density with SGR bold.
    for col, x, y in [(0, 0, 0), (2, 5, 0), (4, 0, 15), (6, 5, 15)]:
        dots = cell(col, 6).convert("L").point(lambda v: 255 if v > 128 else 0)
        box = dots.getbbox()
        if not box or not (x <= box[0] < box[2] <= x + 5 and y <= box[1] < box[3] <= y + 5):
            return False
    if cell(8, 6) != cell(10, 6):
        return False
    # The joined emoji occupies one two-cell slot, followed by a space.
    joined = image.crop((8, 68, 28, 88))
    if sum(n for n, rgb in joined.getcolors(400) if max(rgb) - min(rgb) > 80) < 30:
        return False
    # Emoji, regional indicator pair, and VS16 heart in their own two-cell slots.
    return (pixels(8, lambda r, g, b: r > 180 and g > 120 and b < 100) > 40
            # COLRv1 shades the white field of the flag with a gradient.
            and pixels(38, lambda r, g, b: min(r, g, b) > 155 and max(r, g, b) - min(r, g, b) < 18) > 100
            and pixels(38, lambda r, g, b: r > 150 and g < 90 and b < 120) > 10
            and pixels(68, lambda r, g, b: r > 180 and g < 90 and b < 90) > 80)


def has_color(image, color, minimum):
    counts = image.crop((0, 0, 320, 100)).getcolors(32000)
    return any(rgb == color and count >= minimum for count, rgb in counts)


def divider(image, x, top, bottom):
    return image.crop((x, top, x + 2, bottom)).convert("L").getextrema()[0] > 80


def browser_page(image, color):
    # Exclude the browser toolbar and form, keep the entire viewport below.
    return image.crop((8, 68, 1008, 748)).getcolors(1) == [(680000, color)]


def player_frame(image, reverse=False):
    # A 2:1 image centered on the cell grid, including both black margins.
    return image.getbbox() == (8, 108, 1008, 608) and bars(image, reverse=reverse, large=True)


def image_bars(image, name, *, kitty_size=(32, 24)):
    # Input is a 96x48 PNG. Chafa doubles it and fastfetch uses a
    # 200x100 logo. Timg emits ESC P q twice. The second DCS restarts
    # the image and its introducer must not paint two extra pixels.
    sizes = {"sixel": (96, 48), "kitty": kitty_size, "fetch-logo": (200, 100), "fetch-kitty": (96, 48),
             "chafa": (192, 96), "timg": (96, 48)}
    # Chafa 1.18 fills the requested 20-column width.
    if name == "chafa" and image.getpixel((207, 8))[2] > 200:
        sizes[name] = (200, 100)
    w, h = sizes[name]
    if name == "kitty":
        # Bound the colored pixels even when the gray caret sits below them.
        red, _, blue = image.crop((8, 8, 108, 108)).split()
        if ImageChops.difference(red, blue).getbbox() != (0, 0, w, h):
            return False
    frame = image.crop((8, 8, 8 + w, 8 + h))
    if frame.getbbox() != (0, 0, w, h) or not bars(frame, minimum=w * h * 0.42):
        return False
    # Reject even a single missing scanline or gap at the color seam.
    red, _, blue = frame.split()
    if ImageChops.add(red, blue).getextrema()[0] < 225:
        return False
    if name in ("chafa", "timg", "sixel"):
        return image.crop((8 + w, 8, 1008, 8 + h)).getbbox() is None
    return True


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
def machine(artifacts, provision=None, *, base=None, seed=None, display=(1024, 768),
            virgl=False, audio=False, guest_cls=Guest, outputs=1, bochs=False,
            edid=True, kernel_boot=None, ovmf=None, virtio_tablet=False, require_kvm=False):
    with tempfile.TemporaryDirectory(prefix="bcon-") as directory:
        tmp = Path(directory)
        if base is None:
            base = CACHE / ("base.qcow2" if provision else "apps.qcow2")
        disk = provision or tmp / "disk"
        network = "user,model=virtio-net-pci,"
        if not provision:
            network += "restrict=on,"
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2",
                        "-b", base, disk] + (["12G"] if seed else []), check=True)
        env = virgl_environment(tmp, display) if virgl else None
        adapter = "virtio-vga-gl" if virgl else "virtio-vga"
        adapter = "VGA,vgamem_mb=16" if bochs else f"{adapter},max_outputs={outputs}"
        if outputs > 1:
            adapter += ",id=bcon_gpu"
        if not edid:
            adapter += ",edid=off"
        chipset = "q35,accel=kvm" if require_kvm else "q35,accel=kvm:tcg"
        cmd = ["qemu-system-x86_64", "-machine", chipset, "-cpu", "max", "-smp", "4", "-m", "4096",
               "-display", "sdl,gl=on" if virgl else "none", "-vga", "none",
               "-device", f"{adapter},xres={display[0]},yres={display[1]}",
               "-device", "qemu-xhci", "-device", "virtio-tablet-pci" if virtio_tablet else "usb-tablet,id=bcon_tablet",
               "-no-reboot",
               "-nic", network + "hostfwd=tcp:127.0.0.1:0-:22",
               "-drive", f"file={disk},if=virtio,format=qcow2",
               "-qmp", f"unix:{tmp}/qmp,server=on,wait=off", "-serial", f"file:{artifacts}/serial.log"]
        if ovmf:
            # Never write to the shared firmware variable store.
            shutil.copyfile(ovmf / "OVMF_VARS_4M.fd", tmp / "vars.fd")
            cmd.extend(["-drive", f"if=pflash,format=raw,readonly=on,file={ovmf}/OVMF_CODE_4M.fd",
                        "-drive", f"if=pflash,format=raw,file={tmp}/vars.fd"])
        if kernel_boot:
            kernel, initrd, cmdline = kernel_boot
            cmd.extend(["-kernel", kernel, "-initrd", initrd, "-append", cmdline])
        if seed:
            cmd.extend(["-cdrom", str(seed)])
        if audio:
            cmd.extend(["-audiodev", f"wav,id=av,path={artifacts}/audio.wav,out.frequency=48000",
                        "-device", "intel-hda", "-device", "hda-output,audiodev=av"])
        with (artifacts / "qemu.log").open("w") as log, subprocess.Popen(cmd, stderr=log, env=env) as vm:
            guest = guest_cls(tmp, artifacts)
            guest.virgl = virgl
            guest.vm = vm
            guest.display = display
            try:
                guest.connect()
                if require_kvm and not guest.qmp("query-kvm")["enabled"]:
                    raise RuntimeError("KVM is required")
                yield guest
            finally:
                with suppress(Exception):
                    guest.frame("last")
                if not provision and hasattr(guest, "ssh") and vm.poll() is None:
                    with suppress(Exception):
                        (artifacts / "bcon.log").write_text(guest.shell("if test -f bcon.log; then cat bcon.log; fi"))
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


def unit_binary(*, release=False):
    build = subprocess.check_output(
        ["cargo", "test", "--locked", "--bin", "bcon", "--no-run",
         *(["--release"] if release else []), "--message-format=json-render-diagnostics"], cwd=ROOT)
    binary, = [msg["executable"] for msg in map(json.loads, build.splitlines())
               if msg.get("executable") and msg["profile"]["test"]]
    return binary


def guest_units(artifacts):
    """Run tests that need a login seat or another UID inside the disposable VM."""
    binary = unit_binary()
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
    parser.add_argument("--virgl", action="store_true", help="use offscreen SDL GL scanout and virgl capture")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--only", nargs="+", choices=(*CASES, "paste-confirm", "fetch-kitty", "scroll-cache", "ime-timeout", "ime-search-timeout"), default=CASES)
    group.add_argument("--guest-unit", action="store_true", help="test PTY ownership and libseat in the guest")
    args = parser.parse_args()
    if not (CACHE / "base.qcow2").exists():
        parser.error("run bash tests/automation/qemu/prepare.sh first")
    artifacts = Path(tempfile.mkdtemp(prefix="run-", dir=CACHE))
    print(artifacts, flush=True)
    if args.guest_unit:
        if args.virgl:
            parser.error("--virgl requires display tests")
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
        with machine(artifacts, virgl=args.virgl) as guest:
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
