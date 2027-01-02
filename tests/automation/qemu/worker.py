#!/usr/bin/python3
"""Run one fixture at a time inside bcon's foreground PTY."""
import base64
import os
from pathlib import Path
import subprocess
import sys
import termios
import time
import tty
import zlib

from scenarios import DOCUMENT, OUTPUT, TUI


def display(text):
    print(text, end="", flush=True)


def check_paste():
    import select

    # casty receives Ctrl+V as a normal key, then requests the clipboard.
    previous = termios.tcgetattr(0)
    try:
        tty.setraw(0)
        clipboard = "\033]52;c;" + base64.b64encode(b"paste-test").decode() + "\a"
        query = "\033]52;c;?\a"
        display(clipboard + query)
        if select.select([0], [], [], .2)[0]:
            raise AssertionError("unsolicited clipboard read")
        Path("paste.ready").touch()
        if os.read(0, 1) != b"\x16":
            raise AssertionError("missing Ctrl+V")
        display(query)
        if not select.select([0], [], [], 3)[0] or sys.stdin.buffer.read(len(clipboard)) != clipboard.encode():
            raise AssertionError("unexpected OSC 52 reply")
    finally:
        termios.tcsetattr(0, termios.TCSANOW, previous)


def run(case, *, check_removal=False):
    display("\033[2J\033[H")
    if case in ("input", "vt"):
        display("\033[48;2;17;153;221m" + " " * 20 + "\033[0m\r\n")
        display("bcon input > ")
    elif case in ("paste-bytes", "paste-confirm", "drag-history", "copy-history", "kitty-pad"):
        import select
        previous = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            if case in ("paste-bytes", "paste-confirm"):
                data = base64.b64encode(b"a\r\nb\nc\rd\x03\x1b\x7fZ").decode()
                display(f"\033]52;c;{data}\aPlain")
            elif case in ("drag-history", "copy-history"):
                if case == "copy-history":
                    display("\033[3J")
                display("\033[?2004h" + "\r\n".join(f"row{i:03}" for i in range(90)))
            else:
                display("\033[>11ukeypad")
            Path(case + ".ready").touch()
            data = bytearray()
            while select.select([0], [], [], 8)[0]:
                data.extend(os.read(0, 4096))
                if case in ("paste-bytes", "paste-confirm") and data == b"a\rb\rc\rd   Z":
                    value = base64.b64encode(b"a\r\nb\nc\rd\x03\x1b\xc2\x9b").decode()
                    display(f"\033[?2004h\033]52;c;{value}\a\r\nBracket")
                if case == "kitty-pad" and data.endswith(b"\033[13u"):
                    break
                if data.endswith(b"\033[201~"):
                    break
            if case == "kitty-pad":
                # Start after the sentinel release. A modifier from the
                # preceding paste can still be held when this PTY enables flags.
                _, sentinel, data = data.partition(b"\033[113;1:3u")
                assert sentinel, data
            if case in ("drag-history", "copy-history"):
                # Both shortcuts and pointer release must copy more than one viewport of consecutive rows.
                assert data.startswith(b"\033[200~") and data.endswith(b"\033[201~"), data
                rows = data[6:-6].splitlines()
                if case == "copy-history":
                    assert len(rows) == 90, rows
                assert len(rows) > 37 and rows[-1] == b"row089", rows
                assert rows == [f"row{i:03}".encode() for i in range(90 - len(rows), 90)], rows
                data = b"ok"
            Path(case + ".received").write_bytes(data)
        finally:
            display("\033[<u" if case == "kitty-pad" else "\033[?2004l")
            termios.tcsetattr(0, termios.TCSANOW, previous)
        return
    elif case == "kitty-state":
        previous = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            display("\033]30001\a\033]21;1=#1199dd\a\033[41m" + " " * 20 + "\033[0m")
            display("\033]99;i=job;Started\a")
            Path(case + ".ready").touch()
            os.read(0, 1)
            display("\033]30101\a\033]99;i=job:u=2;Failed\a")
            os.read(0, 1)
            display("\033]99;i=job:p=close;\a")
            os.read(0, 1)
        finally:
            termios.tcsetattr(0, termios.TCSANOW, previous)
        return
    elif case == "key-modes":
        import select
        previous = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            # Check replies from the running terminal before sending physical keys.
            display("\033P$qm\030\033P+q544e\032\033]4;1;?\033[>4;2m\033[?4m\033[>4n\033[?4m\033[?15n"
                    "\033P2$t4/7\033\\\033[2$w\033[?5W"
                    "\033[#P\033]4;1;#123456\007\033[#P\033]4;1;#abcdef\007"
                    "\033[#Q\033]21;1=?\007\033[#Q"
                    "\033[48;2;17;153;221m\033[32;4;2;6;9$x\033[m"
                    "\033[4;2;6;9;1;4;12;1$v\033[4;2;6;9$z\033[4;12;6;19#|"
                    "\033[31m\033[#{\033[32m\033[#}\033P$qm\033\\\033[m")
            expected = b"\033[>4;2m\033[>4;0m\033[?13n\033P2$u4/7\033\\\033]21;1=rgb:12/34/56\007\033[0;48;2;17;153;221m\033P1$r0;31m\033\\"
            reply = bytearray()
            while len(reply) < len(expected) and select.select([0], [], [], 3)[0]:
                reply.extend(os.read(0, 256))
            assert reply == expected, reply
            reports = []
            for text in ("\033[?8l\033[?67;1037h\033[20hdisabled", "\033[?8h\033[?67;1037l\033[20lenabled"):
                display(("\033[2J" if reports else "") + "\033[H" + text)
                if not reports:
                    Path(case + ".ready").touch()
                data = bytearray()
                while not data.endswith(b"\x7f" if not reports else b"\033[3~") and select.select([0], [], [], 5)[0]:
                    data.extend(os.read(0, 256))
                reports.append(bytes(data))
            disabled, enabled = reports
            ok = disabled == b"a\r\n\x08\x7f" and enabled.startswith(b"aa") and enabled.lstrip(b"a") == b"\r\x7f\033[3~"
            Path(case + ".received").write_text("ok" if ok else repr(reports))
        finally:
            display("\033[?8h\033[?67;1037l\033[20l")
            termios.tcsetattr(0, termios.TCSANOW, previous)
        return
    elif case == "kitty-keys":
        import re
        import select
        previous = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            display("\033[>13ualternate keys")
            Path(case + ".ready").touch()
            data = bytearray()
            while not data.endswith(b"\033[13u") and select.select([0], [], [], 4)[0]:
                data.extend(os.read(0, 256))
            # Ignore standalone modifier reports. Check printable keys in order.
            Path(case + ".received").write_bytes(b"".join(re.findall(rb"\x1b\[[0-9]+:[0-9:]+;[0-9]+u", data)))
        finally:
            display("\033[<u")
            termios.tcsetattr(0, termios.TCSANOW, previous)
        return
    elif case in ("events", "split-drag", "receiver", "ime-timeout"):
        if case == "receiver":
            display("\033]777;notify;Build ready;\007\033[48;2;17;153;221m" + " " * 20 + "\033[0m\r\n")
        display("Input events > ")
        previous = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            display("\033[?1000h\033[?1006h")
            Path(case + ".ready").touch()
            data = bytearray()
            while not data.endswith(b"\r"):
                data.extend(os.read(0, 256))
                if case == "events" and data.endswith(b"\x10"):
                    display("\033[?9h\033[2;1HXclick")
                if case == "events" and data.endswith(b"u"):
                    display("\033[?9;1006l\033[?1000;1005h\033[3;1Hutfmouse\033]666;vte.progress.hint=1;vte.progress.value=65\033\\")
                if case == "events" and data.endswith(b"v"):
                    display("\033[?1015h\033=\033[4;1Hdecimal\033]9;4;3;65\007")
                if case in ("split-drag", "receiver") and data.endswith((b"a", b"b")):
                    Path(case + ".focused").touch()
            Path(case + ".received").write_bytes(data[:-1])
        finally:
            display("\033]9;4;0\007\033>\033[?9;1005;1006;1015;1000l")
            termios.tcsetattr(0, termios.TCSANOW, previous)
        return
    elif case == "sized-text":
        display("\033]66;w=2;A\a \033]66;w=1;日\a  Z\r\n"
                "\033]17;#112233\a\033]19;#ff0000\a  █  \r\n"
                "\033]R\033]Pa11aAcc\033[3;196;238;51;85}\033[1;196}\033[2;10}  █  \033[m\r\n")
    elif case == "path-paste":
        value = base64.b64encode(b"one\r\ntwo\n").decode()
        display(f"\033]52;c;{value}\a\033]1337;CurrentDir=/tmp/a=b;c\aPath > ")
    elif case == "word-search":
        display("cat cats scat cat2\r\n(a(b)c)\r\nstart 日本語 end\033[2;1H")
    elif case == "url-copy":
        display("\033]8;;https://example.org/target\aLabel\033]8;;\a\r\n"
                + "".join(f"https://example.org/{i}\r\n" for i in range(2, 11))
                + "Paste > \033[?1006h\033[?1003h")
    elif case == "clipboard":
        data = base64.b64encode("bcon-52".encode()).decode()
        display(f"\033]52;c;{data}\aPaste > ")
    elif case == "eza-link":
        Path("eza-target.txt").touch()
        subprocess.run(["eza", "--hyperlink", "eza-target.txt"], check=True)
    elif case == "link":
        Path("link-target.txt").touch()
        subprocess.run(["ls", "--hyperlink=auto", "link-target.txt"], check=True)
    elif case == "sixel":
        subprocess.run(["img2sixel", "colors.png"], check=True)
    elif case in ("kitty-shm", "console-media"):
        import tempfile

        if case == "kitty-shm":
            subprocess.run([sys.executable, "kitty-shm-login.py"], check=True,
                           env=dict(os.environ, BCON_TEST_FILE_TIMING="1"))
        else:
            check_paste()
        display("\033[2J\033[H")

        def send(row, missing=False):
            with tempfile.NamedTemporaryFile(dir="/dev/shm", delete=False) as shared:
                shared.write(row * 24)
            path = Path(shared.name)
            if missing:
                path.unlink()
            payload = base64.b64encode(path.name.encode()).decode()
            display(f"\033[H\033_Ga=T,t=s,f=24,s=32,v=24,S=2304,q=2;{payload}\033\\")
            return path

        red, blue = b"\xff\x00\x00" * 16, b"\x00\x00\xff" * 16
        first = send(red + blue)
        Path(case + ".ready").touch()
        input()
        if first.exists():
            raise AssertionError("First SHM frame still linked")
        display("\033_Ga=d,d=A,q=2;\033\\")
        send(red + blue, missing=True)
        last = send(blue + red)
        input()
        if last.exists():
            raise AssertionError("Last SHM frame still linked")
        display("\033_Ga=d,d=A,q=2;\033\\")
        return
    elif case == "planes":
        delete = "\033_Ga=d,d=A,q=2;\033\\"
        display("\033[?25l")
        for i, z in enumerate((1, 1, 1, -1, 1, -1, 1)):
            text = "guard" if i in (2, 3) else ""
            if i >= 5:
                text = "guard\033[12;5Hsubtitle"
            display(delete + "\033[2J\033[H" + text + "\033[6;1H")
            if i == 0:
                # Leave a second placement in scrollback before the first video frame.
                display("\033[H\033_Ga=T,i=76,f=24,s=1,v=1,q=2;AP8A\033\\\033[S\033[6;1H")
            a, b = (b"\xff\x00\x00", b"\x00\x00\xff")
            if i % 2:
                a, b = b, a
            if i == 4:
                a, b = a + b"\x00", b + b"\xff"
            data = base64.b64encode((a * 500 + b * 500) * 500).decode()
            header = f"a=T,f={len(a)*8},s=1000,v=500,i=77,C=1,z={z},"
            for start in range(0, len(data), 4096):
                more = int(start + 4096 < len(data))
                display(f"\033_G{header}q=2,m={more};{data[start:start+4096]}\033\\")
                header = ""
            Path(case + ".ready").touch()
            input()
        display(delete + "\033[2;1H\033[?25h")
        input()
        return
    elif case == "kitty":
        # The standalone runner also checks the frame after deletion.
        if check_removal:
            display("\033[6;1Hretained\033[H")
        pixels = (b"\xff\x00\x00" * 16 + b"\x00\x00\xff" * 16) * 24
        display("\033_Ga=T,f=24,s=32,v=24,q=2;" + base64.b64encode(pixels).decode() + "\033\\")
    elif case == "alternate":
        display("\033[48;2;179;89;206m" + " " * 24 + "\033[0m")
        display("\033[?1049h\033[48;2;237;91;63m" + " " * 24 + "\033[0m")
    elif case in ("bash", "zsh"):
        # Exercise prompt, pre-exec and exit-status hooks in interactive shells.
        directory = Path(case + "-rc").resolve()
        directory.mkdir()
        starship = directory / "starship.toml"
        starship.write_text("add_newline = false\nformat = 'bcon shell > '\n")
        hooks = r"""
mark() { printf '\033]133;%s\007' "$1"; }
prompt() {
    status_code=$?
    if [ -n "$seen" ]; then mark "D;$status_code"; fi
    seen=yes
    mark A
    PS1="$(starship prompt)$(printf '\033]133;B\007')"
}
PS1="$(printf 'bcon shell > \033]133;B\007')"
"""
        if case == "bash":
            hooks += "PROMPT_COMMAND=prompt\nPS0=\"$(printf '\\033]133;C\\007')\"\n"
            args = ["bash", "--rcfile", str(directory / ".bashrc"), "-i"]
        else:
            hooks += "precmd() { prompt; }\npreexec() { mark C; }\n"
            args = ["zsh", "-i"]
        (directory / f".{case}rc").write_text(hooks)
        Path(case + ".ready").touch()
        subprocess.run(args, env=dict(os.environ, ZDOTDIR=str(directory), STARSHIP_CONFIG=str(starship)), check=True)
        # Verify the saved output in the PTY, outside the interactive shell.
        if check_removal:
            Path(case + ".paste").touch()
            Path(case + ".received").write_text(input())
        return
    elif case == "tmux-panes":
        Path(case + ".ready").touch()
        subprocess.run(["tmux", "-L", "panes", "-f", "/dev/null",
                        "new-session", "echo west; cat", ";",
                        "split-window", "-h", "echo east; cat"], check=True)
        return
    elif case == "fetch-kitty":
        # Without explicit dimensions fastfetch queries the cursor position
        # to find the first text column after the image.
        subprocess.run(["fastfetch", "--structure", "OS:Kernel", "--kitty-direct",
                        str(Path("colors.png").resolve())], check=True)
    elif case == "fetch-logo":
        # Use a pre-encoded Sixel logo so this check needs no ImageMagick.
        with open("logo.six", "wb") as logo:
            subprocess.run(["img2sixel", "-w", "200", "-h", "100", "colors.png"],
                           stdout=logo, check=True)
        subprocess.run(["fastfetch", "--raw", str(Path("logo.six").resolve()), "--logo-width", "20",
                        "--logo-height", "5", "--structure", "OS:Kernel:Terminal"], check=True)
    elif case == "tmux":
        subprocess.run(["tmux", "-L", "test", "-f", "/dev/null", "new-session",
                        "tmux set -s set-clipboard on && tmux set-buffer -w tmux52 && sleep .5"],
                       check=True)
        display("Paste tmux clipboard > ")
    elif case == "nvim52":
        subprocess.run(["nvim", "--clean", "-i", "NONE", "-n",
                        "+lua require('vim.ui.clipboard.osc52').copy('+')({'nvim52'}, 'v')",
                        "+sleep 300m", "+qa"], check=True)
        display("Paste Neovim clipboard > ")
    elif case == "unicode":
        display("日本語 かな 漢字\r\n😀 🇯🇵 ❤️\r\nが か\u3099 か X\r\n👩‍💻 X"
                "\r\nx x\u0301 x\u0323 x\r\n葛\U000e0100 X 葛\U000e01ef X"
                "\r\n⠁ ⠈ ⡀ ⢀ ⣿ \033[1m⣿\033[0m")
    elif case == "scroll-cache":
        rows = [f"row{i:02} 日本語 " + "abcd" * 18 for i in range(41)]
        display("\033[2 q" + "\r\n".join(rows[:37]))
        Path(case + ".ready").touch()
        for i in range(37, 41):
            while not Path(f"shift-{i}").exists():
                time.sleep(.02)
            display("\r\n" + rows[i])
        while not Path("repaint-scroll").exists():
            time.sleep(.02)
        display("\033[?2026h\033[2J\033[H" + "\r\n".join(rows[-37:]) + "\033[?2026l")
        Path("repaint-scroll.done").touch()
        input()
        return
    elif case == "row-damage":
        rows = [f"line {n:02} 日本語" for n in range(34)]
        # Exercise ink crossing a cell edge on both unchanged neighbours
        # and on the edited line, including removal of the old decorations.
        rows[15] += "  \033[3;4mfgj_ -> e\u0301\033[m"
        rows[17] += "  \033[3;53mÅÉ fff ==\033[m"
        rows[16] += "  \033[4:3m消去 g\u0323\033[m"
        display("\033[2 q" + "\r\n".join(rows))
        Path(case + ".ready").touch()
        for n, row in enumerate((16, 16, 16, 16, 2, 29, 28, 28)):
            while not Path(f"edit-{n}").exists():
                time.sleep(.02)
            rows[row] = f"edit{n} 日本語"
            if n in (0, 2):
                rows[row] += "  \033[3;4;48;5;25mÅf\u0301gj_ 罫線\033[m"
            display(f"\033[{row + 1};1H\033[K{rows[row]}")
        while not Path("repaint").exists():
            time.sleep(.02)
        display("\033[?2026h\033[2J\033[H" + "\r\n".join(rows) + "\033[29;13H\033[?2026l")
        Path("repaint.done").touch()
        # Transition from the dense retained target to sparse direct drawing.
        # Keep ink in both guard rows and erase a longer prompt on the last edit.
        # Non-black margins expose incomplete clears after switching targets.
        scene = "\033]11;#142337\007\033[2J\033[Hheader\033[2;1H日本語 above\033[4;1Hbelow e\u0301"
        for n in range(8):
            while not Path(f"prompt-{n}").exists():
                time.sleep(.02)
            line = f"\033[3;1H\033[Kprompt{n} \033[35m日本語\033[0m" + (" tail" if n % 2 == 0 else "")
            display("\033[?2026h" + (scene if n == 0 else "") + line + "\033[?2026l")
        while not Path("prompt-repaint").exists():
            time.sleep(.02)
        display("\033[?2026h" + scene + line + "\033[?2026l")
        Path("prompt-repaint.done").touch()
        input()
        display("\033]111\007")
        return
    elif case == "wide-cursor":
        display("\033[4;1H界after\033[4;1H\033[4h❤")
        display("\ufe0f\033[4l\033[H日本語\033[2;1H界\033[3;1H界\033[48;2;17;153;221m"
                "\033[2;2H\033[@\033[3;1H\033[P\033[0m"
                "\033[5;1H\033[5W\033[?5W\ttabs\033[2 q\033[1;3H")
        Path(case + ".ready").touch()
        while not Path("move-cursor").exists():
            time.sleep(.05)
        cols = os.get_terminal_size().columns
        Path("wide-columns").write_text(str(cols))
        display(f"\033[1;{cols-1}H本")
        while not Path("leave-margin").exists():
            time.sleep(.05)
        display("\033[1;9H")
        input()
        # Keep the steady block for later captures. DECSCUSR 0 would
        # enable blinking and make the next image depend on capture time.
        display("\033[2 q")
        return
    elif case == "geometry":
        display("┌────┬────┐\r\n│    │    │\r\n├────┼────┤\r\n│    │    │\r\n└────┴────┘\r\n")
        display("██▀▀▄▄▌▐\r\n")
    elif case == "history":
        # Force eviction before the visible range. The last line also
        # exercises promotion to full cells for a wide glyph and SGR.
        display("".join(("\033]1337;SetMark\a" if i == 11920 else "")
                        + f"{i:05d} " + "abcdefgh" * 8 + "\r\n" for i in range(11999)))
        display("11999 日本語 \033[1mfinished\033[0m")
        # Start tracking only after bcon has scrolled back three rows.
        previous = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            Path(case + ".ready").touch()
            while not Path("history.track").exists():
                time.sleep(.02)
            display("\033[?1000;1006h\033[5n")
            data = bytearray()
            while not data.endswith(b"\033[0n"):
                data.extend(os.read(0, 256))
            Path("history.tracking").touch()
            data.clear()
            while not data.endswith(b"\r"):
                data.extend(os.read(0, 256))
            Path(case + ".received").write_bytes(data[:-1])
        finally:
            display("\033[?1000;1006l")
            termios.tcsetattr(0, termios.TCSANOW, previous)
        return
    elif case in ("wheel", "touchpad"):
        display("scrollback\r\n" + "scrolling\r\n"*36 + "bottom")
    elif case == "mouse":
        display("dragtext here       \033[8mX\033[0m 日Z\r\nPaste > ")
    elif case == "split-load":
        display("leftpane > ")
    elif case == "ime-bottom":
        display("\033[37;99H")
    elif case in ("ime-search", "ime-search-timeout"):
        Path("search-tty").write_text(os.ttyname(0))
        display("日本語 > Build42 ")
    elif case == "ime-edge":
        display("\033[1;99H")
    elif case in ("ime", "ime-flag"):
        display("Mozc > ")
    elif case in OUTPUT:
        if case == "delta":
            with open("change.diff", "rb") as diff:
                subprocess.run(OUTPUT[case], stdin=diff, cwd="repo", check=True)
        else:
            subprocess.run(OUTPUT[case], check=True)
    elif case in TUI:
        Path(case + ".ready").touch()
        subprocess.run(TUI[case][0], check=True)
        return
    elif case in ("emacs", "doom"):
        Path("edit.txt").write_text(DOCUMENT)
        args = ["emacs", "-nw"]
        if case == "emacs":
            args.append("-Q")
        args.extend(["edit.txt", "--eval",
                     f'(progn (setq confirm-kill-emacs nil) (goto-char (point-min)) (with-temp-file "{case}.ready" (insert "ok")))'])
        subprocess.run(args, check=True)
        return
    elif case in ("nvim", "lazyvim"):
        Path("edit.txt").write_text(DOCUMENT)
        args = ["nvim"]
        if case == "nvim":
            args.append("--clean")
        args.extend(["-n", "-i", "NONE", "edit.txt",
                     f"+call writefile(['ready'], '{case}.ready')"])
        subprocess.run(args, check=True)
        return
    else:
        raise ValueError(case)
    Path(case + ".ready").touch()
    Path(case + ".received").write_text(input())
    if case == "url-copy":
        display("\033[?1003l\033[?1006l")
    if case == "sized-text":
        display("\033]117\a\033]119\a")
    if case == "kitty" and check_removal:
        display("\033[Habc\033[2;1H\033[2K\033[5;1Hupdated")
        input()
        # Remove the placement without clearing or rewriting the surrounding text.
        display("\033_Ga=d,d=A,q=2;\033\\")
        input()
        # Three bands. Only the first placement fits in rows 2 through 5.
        bands = b"".join(rgb * 200 for rgb in (b"\xff\0\0", b"\0\xff\0", b"\0\0\xff"))
        picture = "\033_Ga=T,f=24,s=10,v=60,q=2;" + base64.b64encode(bands).decode() + "\033\\"
        display("\033[?25l\033[2;1H" + picture + "\033[4;5H" + picture + "\033[2;5r\033[S")
        input()
        display("\033[3T")
        input()
        display("\033[r\033[2J\033[H\033[?25h")
        # Yazi's Unicode Kitty driver leaves both cell counts implicit.
        pixels = (b"\xff\x00\x00" * 30 + b"\x00\x00\xff" * 30) * 40
        display("\033_Ga=T,U=1,i=42,f=24,s=60,v=40,q=2;" + base64.b64encode(pixels).decode() + "\033\\")
        marks = "\u0305\u030d\u030e\u0310\u0312\u033d"
        for row in range(2):
            display(f"\033[{row + 1};1H\033[38;2;0;0;42m" + "".join(
                "\U0010eeee" + marks[row] + col for col in marks))
        display("\033[0m\033[8;1H")
        input()
        display("\033_Ga=d,d=I,i=42,q=2;\033\\")
        # C=1 keeps the cursor next to the label. Both move with the text.
        display("\033[2J\033[4;1H\033_Ga=T,i=43,C=1,c=6,r=2,f=24,s=1,v=1,q=2;/wAA\033\\"
                "\033[8Canchor\033[8;1H")
        input()
        display("\033[2S")
        input()
        display("\033_Ga=d,d=I,i=43,q=2;\033\\")
        display("\033[2J\033[H\033[?25l\033_Ga=T,i=44,f=24,s=60,v=40,q=2;"
                + base64.b64encode(b"\xff\0\0" * 2400).decode() + "\033\\")
        input()
        display("\033_Ga=f,i=44,r=1,x=10,y=10,f=24,s=20,v=12,q=2;"
                + base64.b64encode(b"\0\xff\0" * 240).decode() + "\033\\")
        input()
        # Two edits share one texture upload at the synchronization boundary.
        display("\033[?2026h")
        for x, y in ((8, 6), (34, 20)):
            display(f"\033_Ga=f,i=44,r=1,x={x},y={y},f=24,s=8,v=5,q=2;"
                    + base64.b64encode(b"\0\0\xff" * 40).decode() + "\033\\")
        display("\033[?2026l")
        input()
        for pixel in (b"\0\xff\0", b"\0\0\xff"):
            display("\033_Ga=f,i=44,f=24,s=60,v=40,q=2;"
                    + base64.b64encode(pixel * 2400).decode() + "\033\\")
        display("\033_Ga=d,d=f,i=44,r=2,q=2;\033\\\033_Ga=d,d=f,i=44,r=1,q=2;\033\\")
        input()
        display("\033_Ga=d,d=F,i=44,q=2;\033\\\033[?25h")
        # Enlarge just the green center of a red 3x3 image.
        red = b"\xff\0\0"
        display("\033[2J\033[H\033[?25l\033_Ga=T,i=45,p=1,C=1,f=24,s=3,v=3,x=1,y=1,w=1,h=1,c=6,r=2,q=2;"
                + base64.b64encode(red * 4 + b"\0\xff\0" + red * 4).decode() + "\033\\")
        input()
        # Edit the hidden top-left pixel, then reveal it with the same placement.
        display("\033_Ga=f,i=45,r=1,f=24,s=1,v=1,q=2;AAD/\033\\"
                "\033[H\033_Ga=p,i=45,p=1,C=1,w=1,h=1,c=6,r=2,q=2;\033\\")
        input()
        display("\033_Ga=d,d=I,i=45,q=2;\033\\\033[?25h")
        # Each 4x4 block has a bright center and black surround. Sampling
        # only the center four texels turns 25% coverage into solid white.
        pattern = b"".join((b"\xff" if x % 4 in (1, 2) and y % 4 in (1, 2) else b"\0") * 3
                           for y in range(80) for x in range(240))
        data = base64.b64encode(zlib.compress(pattern)).decode()
        display("\033[2J\033[H\033[?25l\033_Ga=T,i=49,f=24,s=240,v=80,c=6,r=1,o=z,q=2;" + data + "\033\\")
        input()
        display("\033_Ga=d,d=I,i=49,q=2;\033\\\033[?25h")
        # The left half of each row groups colors by pairs. On the right
        # even a single bilinear sample mixes red with transparent blue.
        red_pixel, clear_blue = b"\xff\0\0\xff", b"\0\0\xff\0"
        row = (red_pixel * 2 + clear_blue * 2) * 30 + (red_pixel + clear_blue) * 60
        data = base64.b64encode(zlib.compress(row * 80)).decode()
        display("\033[2J\033[H\033[?25l\033_Ga=T,i=50,f=32,s=240,v=80,c=6,r=1,o=z,q=2;" + data + "\033\\")
        input()
        display("\033_Ga=d,d=I,i=50,q=2;\033\\\033[?25h")
        # Half of each footprint is lit. Use distinct colors so each
        # screenshot must come from the new placement.
        for width, height, axis in ((240, 20, "x"), (60, 80, "y"), (480, 160, "both")):
            def stripe(x, y):
                if axis == "both":
                    return (x % 8 in range(2, 6)) == (y % 8 in range(2, 6))
                return (x if axis == "x" else y) % 4 in (1, 2)
            color = {"x": b"\xff\xff\xff", "y": b"\0\xff\0", "both": b"\0\0\xff"}[axis]
            pixels = b"".join(color if stripe(x, y) else b"\0\0\0"
                              for y in range(height) for x in range(width))
            data = base64.b64encode(zlib.compress(pixels)).decode()
            display(f"\033[2J\033[H\033[?25l\033_Ga=T,i=51,f=24,s={width},v={height},c=6,r=1,o=z,q=2;" + data + "\033\\")
            input()
            display("\033_Ga=d,d=I,i=51,q=2;\033\\\033[?25h")
        # An explicit row includes the offset and scrolls away completely.
        display("\033[2J\033[H\033[?25l\033_Ga=T,i=46,f=24,s=1,v=1,c=6,r=1,Y=7,q=2;/wAA\033\\"
                "\033[H\033[S\033[3;1Hoffset")
        input()
        # A natural 20px image starts seven pixels down and leaves a strip.
        data = base64.b64encode(zlib.compress(red * (60 * 20))).decode()
        display("\033_Ga=d,d=I,i=46,q=2;\033\\\033[2J\033[H"
                "\033_Ga=T,i=46,f=24,s=60,v=20,Y=7,o=z,q=2;" + data + "\033\\"
                "\033[H\033[S\033[3;1Hstrip")
        input()
        display("\033_Ga=d,d=I,i=46,q=2;\033\\\033[?25h")
        # Stay below the quarter-screen KMS threshold to exercise GLES.
        # Paint the base first so both distant edits see an existing texture.
        data = base64.b64encode(zlib.compress(red * (600 * 300))).decode()
        display("\033[2J\033[H\033[?25l\033_Ga=T,i=47,f=24,s=600,v=300,o=z,q=2;" + data + "\033\\")
        input()
        display("\033[?2026h")
        for x, y, pixel in ((0, 0, b"\0\xff\0"), (580, 280, b"\0\0\xff")):
            display(f"\033_Ga=f,i=47,r=1,x={x},y={y},f=24,s=20,v=20,q=2;"
                    + base64.b64encode(pixel * 400).decode() + "\033\\")
        display("\033[?2026l")
        input()
        display("\033_Ga=d,d=I,i=47,q=2;\033\\\033[2J\033[H"
                "\033_Ga=T,i=49,C=1,c=6,r=2,f=32,s=1,v=1,q=2;AAD/gA==\033\\"
                "\033_Ga=T,i=48,C=1,c=6,r=2,f=24,s=1,v=1,q=2;/wAA\033\\")
        input()
        display("\033_Ga=d,d=I,i=49,q=2;\033\\")
        input()
        display("\033_Ga=d,d=I,i=48,q=2;\033\\\033[?25h")
    if case == "sixel" and check_removal:
        # A transmit-only Kitty command must leave the Sixel pixels intact.
        display("\033_Ga=t,i=4294967295,f=24,s=1,v=1,q=2;AAD/\033\\"
                "\033_Ga=d,d=A,q=2;\033\\\033[5;1Hretained")
        input()
        display("\033_Ga=d,d=I,i=4294967295,q=2;\033\\")
        display("\033[2J\033[H\033[?1070l\033Pq#42;2;100;0;0!20~\033\\"
                "\033[2;1H\033Pq#42!20~\033\\\033[?1070h"
                "\033[3;1H\033Pq#42!20~\033\\\033[4;1Hpalette")
        input()
        display("\033[2J\033[H\033Pq#1;2;100;0;0!10~#2;2;0;100;0!10~#3;2;0;0;100!10~\033\\"
                "\033[1;2H\033[@\033[3;1Hinserted")
        input()
        display("\033[1;2H\033[2P\033[3;1Hdeleted ")
        input()
        display("\033[?25l\033[2J\033[H\033Pq#1;2;100;0;0!30~\033\\\033[H❤")
        while not Path("sixel-widen").exists():
            time.sleep(.02)
        display("\ufe0f\033[3;1Hwidened\033[?25h")
        input()
    if case == "alternate":
        display("\033[?1049l")
        input()


if __name__ == "__main__":
    if os.environ.get("TERM_PROGRAM") != "bcon" or not sys.stdin.isatty():
        sys.exit("Expected a bcon PTY")
    if sys.argv[1:] == ["receiver"]:
        run("receiver")
        sys.exit(0)
    if sys.argv[1:] == ["load"]:
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                display("load 日本語 0123456789\r\n" * 80)
                time.sleep(.004)
        except KeyboardInterrupt:
            display("\033[2J\033[Hinterrupted\033[999;999H\033[2 q")
            Path("split-input").write_text(input())
            sys.exit(0)
        sys.exit("Missing Ctrl+C in the busy pane")
    os.environ["SHELL"] = "/bin/bash"
    # bcon launches this same shell for every rootless pane. Only the
    # original pane should consume requests from the host.
    if Path("calibrated").exists():
        os.execl("/bin/bash", "bash")
    alphabet = "".join(map(chr, range(33, 127)))
    display(f"\033[2J\033[H{alphabet}\r\n\033[1m{alphabet}\033[0m\r\n日本語にほんご\r\n")
    while not Path("calibrated").exists():
        display("\033[4;1H\033[48;2;53;184;104m" + " " * 16 + "\033[0m")
        time.sleep(0.1)
    while True:
        display("\033[2J\033[H\033[48;2;53;184;104m" + " " * 16 + "\033[0m bcon ready")
        while not Path("request").exists():
            time.sleep(0.1)
        name = Path("request").read_text().strip()
        Path("request").unlink()
        run(name, check_removal=True)
        Path(name + ".done").touch()
