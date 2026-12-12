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

from scenarios import DOCUMENT, OUTPUT, TUI


def display(text):
    print(text, end="", flush=True)


def run(case):
    display("\033[2J\033[H")
    if case == "input":
        display("\033[48;2;17;153;221m" + " " * 20 + "\033[0m\r\n")
        display("bcon input > ")
    elif case == "events":
        display("Input events > ")
        previous = termios.tcgetattr(0)
        try:
            tty.setraw(0)
            display("\033[?1000h\033[?1006h")
            Path("events.ready").touch()
            data = bytearray()
            while not data.endswith(b"\r"):
                data.extend(os.read(0, 256))
            Path("events.received").write_bytes(data[:-1])
        finally:
            display("\033[?1006l\033[?1000l")
            termios.tcsetattr(0, termios.TCSANOW, previous)
        return
    elif case == "clipboard":
        data = base64.b64encode("bcon-52".encode()).decode()
        display(f"\033]52;c;{data}\aPaste > ")
    elif case == "link":
        Path("link-target.txt").touch()
        subprocess.run(["ls", "--hyperlink=auto", "link-target.txt"], check=True)
    elif case == "sixel":
        subprocess.run(["img2sixel", "colors.png"], check=True)
    elif case == "kitty":
        pixels = (b"\xff\x00\x00" * 16 + b"\x00\x00\xff" * 16) * 24
        display("\033_Ga=T,f=24,s=32,v=24,q=2;" + base64.b64encode(pixels).decode() + "\033\\")
    elif case == "alternate":
        display("\033[48;2;179;89;206m" + " " * 24 + "\033[0m")
        display("\033[?1049h\033[48;2;237;91;63m" + " " * 24 + "\033[0m")
    elif case in ("bash", "zsh"):
        # Exercise prompt, pre-exec and exit-status hooks in interactive shells.
        directory = Path(case + "-rc").resolve()
        directory.mkdir()
        hooks = r"""
mark() { printf '\033]133;%s\007' "$1"; }
prompt() {
    status_code=$?
    if [ -n "$seen" ]; then mark "D;$status_code"; fi
    seen=yes
    mark A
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
        subprocess.run(args, env=dict(os.environ, ZDOTDIR=str(directory)), check=True)
        return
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
        display("日本語 かな 漢字\r\n😀 🇯🇵 ❤️")
    elif case == "geometry":
        display("┌────┬────┐\r\n│    │    │\r\n├────┼────┤\r\n│    │    │\r\n└────┴────┘\r\n")
        display("██▀▀▄▄▌▐\r\n")
    elif case == "history":
        # Force eviction before the visible range. The last line also
        # exercises promotion to full cells for a wide glyph and SGR.
        display("".join(f"{i:05d} " + "abcdefgh" * 8 + "\r\n" for i in range(11999)))
        display("11999 日本語 \033[1mfinished\033[0m")
    elif case in ("wheel", "touchpad"):
        display("scrollback\r\n" + "scrolling\r\n"*36 + "bottom")
    elif case == "mouse":
        display("dragtext here\r\nPaste > ")
    elif case == "ime":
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
    if case == "alternate":
        display("\033[?1049l")
        input()


if __name__ == "__main__":
    if os.environ.get("TERM_PROGRAM") != "bcon" or not sys.stdin.isatty():
        sys.exit("Expected a bcon PTY")
    os.environ["SHELL"] = "/bin/bash"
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
        run(name)
        Path(name + ".done").touch()
