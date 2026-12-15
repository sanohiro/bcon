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

## Monitor shortcuts

Hold each shortcut for **2 seconds** to prevent accidental changes. If a [confirmation prompt](display-selection.md#switching-and-confirming-a-display) appears, release the keys and press `F12` to confirm. Press `Esc` or wait 15 seconds to try to restore the previous display.

| Shortcut | Action | Setting in `[keybinds]` |
|---|---|---|
| `Ctrl+Alt+Shift+P` | Switch to the next monitor | `display_next` |
| `Ctrl+Alt+Shift+R` | Try to restore the previous monitor and mode | `display_restore` |
| `Ctrl+Alt+Shift+S` | Detect monitors again and try a less demanding mode | `display_safe` |

Set any of these bindings to `[]` in `[keybinds]` to disable it.

## Text Selection

Outside copy mode, `Shift+Arrow` and `Shift+Home/End` extend a text selection
from the cursor. While a full-screen application uses the alternate screen
(Neovim, Emacs, less, and similar), bcon passes these keys to the application;
use copy mode to select text there.

| Action | Config key | Default |
|--------|------------|---------|
| Select left / right | `select_left` / `select_right` | `Shift+Left` / `Shift+Right` |
| Select up / down | `select_up` / `select_down` | `Shift+Up` / `Shift+Down` |
| Select to line start / end | `select_home` / `select_end` | `Shift+Home` / `Shift+End` |

Set a binding to an empty array to always pass that key to the application:

```toml
[keybinds]
select_left = []
```

## Mouse controls

Applications that enable mouse tracking receive both side buttons and decide what each click does. For example, a browser can use them for Back and Forward. Tilt the wheel or slide two fingers sideways on a touchpad to scroll horizontally. A three-finger horizontal swipe switches bcon tabs.

Hold `Shift` and drag with the left button to select text while an application is tracking the mouse. `Shift+Middle click` pastes.

In SGR mouse reports, the side buttons use codes `128` and `129`, with `M` for a press and `m` for a release. Horizontal scroll steps use `66` (left) and `67` (right), each with a single `M`. These codes apply to both cell coordinates (mode `1006`) and pixel coordinates (mode `1016`).

## Numeric keypad

With NumLock off, keypad arrows, Home, End, PageUp, PageDown, Insert, and Delete
work like the dedicated navigation keys, including bcon keybinds. With NumLock
on, the keypad continues to enter digits. No extra configuration is required.
The keysym selected by your XKB layout determines the behavior; some layouts
make Shift temporarily reverse NumLock.

## Custom Keybinds

Multiple keys can be assigned to a single action in config:

```toml
[keybinds]
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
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
