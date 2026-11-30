# Keybinds

English | **[Japanese](keybinds.ja.md)**

## Default Keybinds

| Action | Default | Vim | Emacs | Description |
|--------|---------|-----|-------|-------------|
| Copy | `Ctrl+Shift+C` | same | `Ctrl+Shift+W` | Copy selection to clipboard |
| Paste | `Ctrl+Shift+V` | same | `Ctrl+Shift+Y` | Paste from clipboard |
| Screenshot | `PrintScreen` | same | same | Save screenshot as PNG |
| Search | `Ctrl+Shift+F` | same | `Ctrl+Shift+S` | Search in scrollback |
| Copy Mode | `Ctrl+Shift+Space` | same | `Ctrl+Shift+M` | Enter vim-like copy mode |
| Font + | `Ctrl+Plus` | same | same | Increase font size |
| Font - | `Ctrl+Minus` | same | same | Decrease font size |
| Font Reset | `Ctrl+0` | same | same | Reset font size |
| Scroll Up | `Shift+PageUp` | `Ctrl+Shift+U` | `Alt+Shift+V` | Scroll back |
| Scroll Down | `Shift+PageDown` | `Ctrl+Shift+D` | `Alt+Shift+N` | Scroll forward |
| Notifications | `Ctrl+Shift+N` | same | same | Toggle notification panel |
| Mute | `Ctrl+Shift+M` | same | `Alt+Shift+M` | Toggle notification mute |
| Split Right | `Ctrl+Shift+Enter` | same | same | Split pane horizontally |
| Split Down | `Ctrl+Shift+D` | `Ctrl+Shift+\` | `Ctrl+Shift+D` | Split pane vertically |
| Close Pane | `Ctrl+Shift+W` | same | `Alt+Shift+W` | Close active pane |
| Pane Navigate | `Ctrl+Shift+Arrow` | `Ctrl+Shift+H/J/K/L` | `Ctrl+Shift+Arrow` | Move focus between panes |
| Pane Resize | `Ctrl+Shift+Alt+Arrow` | `Ctrl+Shift+Alt+H/J/K/L` | `Ctrl+Shift+Alt+Arrow` | Resize active pane |
| Zoom Pane | `Ctrl+Shift+Z` | same | same | Toggle pane zoom |
| New Tab | `Ctrl+Shift+T` | same | same | Open new tab |
| Close Tab | `Ctrl+Shift+Q` | same | same | Close active tab |
| Next Tab | `Ctrl+Shift+PageDown` | same | same | Switch to next tab |
| Prev Tab | `Ctrl+Shift+PageUp` | same | same | Switch to previous tab |

## Text Selection Keybinds (Scrollback)

These keybinds extend or move the text selection in the scrollback buffer (outside of copy mode). They default to **Shift+Arrow** and **Shift+Home/End** and work regardless of the preset.

| Action | Default | Description |
|--------|---------|-------------|
| Select Left | `Shift+Left` | Extend selection left by one cell |
| Select Right | `Shift+Right` | Extend selection right by one cell |
| Select Up | `Shift+Up` | Extend selection up by one line |
| Select Down | `Shift+Down` | Extend selection down by one line |
| Select Home | `Shift+Home` | Extend selection to start of line |
| Select End | `Shift+End` | Extend selection to end of line |

These can be customized like other keybinds:

```toml
[keybinds]
select_left  = ["shift+left"]
select_right = ["shift+right"]
select_up    = ["shift+up"]
select_down  = ["shift+down"]
select_home  = ["shift+home"]
select_end   = ["shift+end"]
```

To disable a selection keybind, set it to an empty array:

```toml
[keybinds]
select_left = []  # Disables Shift+Left selection
```

## Custom send_text Keybinds

The `send_text` keybind map lets you send arbitrary text or escape sequences to the PTY when a key combination is pressed. This is useful for:
- Sending application-specific shortcuts
- Sending escape sequences for terminal control (e.g., Kitty CSI u protocol)
- Creating macros

```toml
[keybinds.send_text]
# Kitty keyboard protocol (CSI u) examples
"shift+enter"        = "\x1b[13;2u"
"ctrl+enter"         = "\x1b[13;5u"
"ctrl+shift+enter"   = "\x1b[13;6u"
"shift+tab"          = "\x1b[9;2u"
"ctrl+tab"           = "\x1b[9;5u"
"ctrl+shift+tab"     = "\x1b[9;6u"
"ctrl+shift+j"       = "\x1b[74;5u"
"ctrl+shift+k"       = "\x1b[75;5u"
"ctrl+shift+h"       = "\x1b[72;5u"
"ctrl+shift+l"       = "\x1b[76;5u"
"ctrl+shift+bracketleft"  = "\x1b[123;5u"
"ctrl+shift+bracketright" = "\x1b[125;5u"
"alt+shift+up"       = "\x1b[1;4A"
"alt+shift+down"     = "\x1b[1;4B"

# Other escape sequences
"ctrl+l" = "\x1b[H\x1b[2J"    # Clear screen + home cursor
"ctrl+shift+k" = "clear\n"    # Send 'clear' command + Enter
"alt+f" = "\x1bf"             # Alt+F (emacs forward-word)
"f1" = "\x1bOP"               # F1 key sequence (legacy)
```

### Escape Sequence Support

The following escape sequences are supported in `send_text` values:

| Sequence | Meaning |
|----------|---------|
| `\x1b` or `\e` | ESC (0x1B) |
| `\xHH` | Arbitrary byte in hex (e.g., `\x41` = 'A') |
| `\n` | Newline (0x0A) |
| `\r` | Carriage return (0x0D) |
| `\t` | Tab (0x09) |
| `\\` | Literal backslash |
| `\"` | Literal double quote |
| `\'` | Literal single quote |
| `\0ooo` or `\ooo` | Octal byte (e.g., `\033` = ESC) |

### Kitty CSI u Format

The examples above use the **Kitty keyboard protocol CSI u format**: `\x1b[<codepoint>;<modifiers>u`

- **Codepoint** = Unicode codepoint of the key (e.g., Enter=13, Tab=9, j=74, `[`=123)
- **Modifiers** = bitmask: 1=Shift, 2=Alt, 4=Ctrl, 8=Super
  - Shift = 2, Ctrl = 5, Ctrl+Shift = 6, Alt+Shift = 4

This format is recognized by modern terminals (kitty, wezterm, foot, etc.) and applications (neovim, helix, fish, etc.) for precise key identification.

### Example: Tmux-style prefix

```toml
[keybinds.send_text]
"ctrl+a" = "\x01"   # Ctrl+A (tmux prefix)
"ctrl+a,c" = "\x01c" # New window (tmux style)
```

## Copy Mode Keys (Vim-like)

Enter copy mode with `Ctrl+Shift+Space` (default) to navigate and select text using keyboard.

| Key | Action |
|-----|--------|
| `h/j/k/l` | Move cursor |
| `w/b` | Word forward/backward |
| `0/$` | Line start/end |
| `g/G` | Top/bottom of buffer |
| `v` | Start/toggle selection |
| `y` | Yank (copy) and exit |
| `/` | Search |
| `Esc` | Exit copy mode |

## Numeric keypad

With NumLock off, keypad arrows, Home, End, PageUp, PageDown, Insert, and Delete work like the dedicated navigation keys, including bcon keybinds. With NumLock on, the keypad continues to enter digits. No extra configuration is required. The keysym selected by your XKB layout determines the behavior; some layouts make Shift temporarily reverse NumLock.

## Custom Keybinds

Multiple keys can be assigned to a single action in config:

```toml
[keybinds]
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
```