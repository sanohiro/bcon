"""Commands executed in the guest and the virtual keys used to exit them."""

# Short commands leave their output visible until the controller presses Enter.
OUTPUT = {
    "fastfetch": ["fastfetch", "--logo", "none", "--structure", "OS:Kernel:Terminal"],
    "starship": ["starship", "prompt", "--path", "/home/tester/repo"],
    "eza": ["eza", "--icons=always", "colors.png", "worker.py"],
    "chafa": ["chafa", "-f", "sixels", "-s", "20x6", "colors.png"],
    "timg": ["timg", "-ps", "colors.png"],
    "rg": ["rg", "--hyperlink-format=kitty", "--with-filename", "def run", "worker.py"],
    "delta": ["delta", "--hyperlinks", "--paging=never"],
    "ucs": ["ucs-detect", "--test-only", "wide", "--limit-category-time", "2",
            "--save-json", "width.json"],
}

TUI = {
    "btop": (["btop"], ["q"]),
    "yazi": (["yazi", "images"], ["q"]),
    "lazygit": (["lazygit", "-p", "repo"], ["q"]),
    "zellij": (["zellij", "options", "--default-shell", "/bin/bash"], ["e", "x", "i", "t", "ret"]),
    "video": (["mpv", "--no-config", "--no-audio", "--vo=kitty", "--pause",
               "--loop-file=inf", "bars.y4m"], ["q"]),
    "mpv": (["mpv", "--no-config", "--vo=kitty", "--image-display-duration=inf",
             "--no-audio", "colors.png", "reverse.png"], ["q"]),
    "casty": (["casty", "http://127.0.0.1:8765/index.html"], ["ctrl+q"]),
}

DOCUMENT = "original 日本語\n" + "line of text\n" * 60 + "needle target\n"
