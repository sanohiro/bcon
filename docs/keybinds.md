# Keybinds

English | **[Japanese](keybinds.ja.md)**

Configured shortcuts require the exact Ctrl, Shift and Alt combination.
Adding Super leaves the key available to the application. For example,
Ctrl+0 resets the font, while Super+Ctrl+0 can reach a Kitty keyboard
protocol application. Changing modifiers during key repeat does not
start a different configured shortcut.

## Default Keybinds

| Action | Default | Vim | Emacs | Description |
|--------|---------|-----|-------|-------------|
| Copy | `Ctrl+Shift+C` | same | `Ctrl+Shift+W` | Copy selection to clipboard |
| Paste | `Ctrl+Shift+V` | same | `Ctrl+Shift+Y` | Paste from clipboard |
| Screenshot | `PrintScreen` or `Ctrl+Shift+S` | same | `PrintScreen` | Save screenshot as PNG |
| Search | `Ctrl+Shift+F` | same | `Ctrl+Shift+S` | Search in scrollback |
| Labels | `Ctrl+Shift+O` | same | same | [Copy a path, link or hash](#copy-with-labels) by typing its label |
| Copy Mode | `Ctrl+Shift+Space` | same | `Ctrl+Shift+M` | Enter vim-like copy mode |
| IME | `Ctrl+Shift+J` | `Ctrl+Shift+I` | `Ctrl+Shift+J` | Toggle bcon’s Fcitx5 integration |
| Font + | `Ctrl+Plus` | same | same | Increase font size |
| Font - | `Ctrl+Minus` | same | same | Decrease font size |
| Font Reset | `Ctrl+0` | same | same | Reset font size |
| Reset Terminal | `Ctrl+Shift+Escape` | same | same | Reset the active terminal and its modes |
| Scroll Up | `Shift+PageUp` | `Ctrl+Shift+U` | `Alt+Shift+V` | Scroll back |
| Scroll Down | `Shift+PageDown` | `Ctrl+Shift+D` | `Alt+Shift+N` | Scroll forward |
| Previous Prompt | `Ctrl+Shift+PageUp` | same | same | Scroll to the previous shell prompt or [mark](configuration.md#mark-a-line-in-scrollback). The shell must support OSC 133 |
| Next Prompt | `Ctrl+Shift+PageDown` | same | same | Scroll to the next prompt or mark |
| Notifications | `Ctrl+Shift+N` | same | same | Toggle notification panel |
| Mute | `Ctrl+Shift+M` | same | `Alt+Shift+M` | Toggle notification mute |
| Split Right | `Ctrl+Shift+Enter` | same | same | Split pane horizontally |
| Split Down | `Ctrl+Shift+D` | `Ctrl+Shift+\` | `Ctrl+Shift+D` | Split pane vertically |
| Close Pane | `Ctrl+Shift+W` | same | `Alt+Shift+W` | Close active pane |
| Pane Navigate | `Ctrl+Shift+Arrow` | `Ctrl+Shift+H/J/K/L` | `Ctrl+Shift+Arrow` | Move focus between panes |
| Panes and tabs | `Ctrl+Shift+P` | same | same | Show the [single keys for panes and tabs](#panes-and-tabs-with-single-keys) |
| Swap Panes | `Ctrl+Shift+P`, `S`, then `Arrow` | `Ctrl+Shift+P`, `S`, then `H/J/K/L` or `Arrow` | same | Exchange positions with a neighbor and keep focus on the moved pane |
| Pane Resize | `Ctrl+Shift+Alt+Arrow` | `Ctrl+Shift+Alt+H/J/K/L` | `Ctrl+Shift+Alt+Arrow` | Resize active pane |
| Zoom Pane | `Ctrl+Shift+Z` | same | same | Toggle pane zoom |
| New Tab | `Ctrl+Shift+T` | same | same | Open new tab |
| Close Tab | `Ctrl+Shift+Q` | same | same | Close the active tab and return to the most recently used open tab. Press it twice to close several panes. In the only tab, it closes just the active pane |
| Next Tab | `Ctrl+PageDown` | same | same | Switch to next tab. Hold to stop at the last tab, press again to wrap |
| Prev Tab | `Ctrl+PageUp` | same | same | Switch to previous tab. Hold to stop at the first tab, press again to wrap |
| Select Tab 1-9 | `Alt+1` to `Alt+9` | same | | Switch to the tab with that number. Emacs uses these keys for numeric arguments. If there is no such tab, the application receives the key. In `[keybinds]`, the first entry of `select_tab` selects tab 1, the second tab 2 and so on |
| Name Tab | `Ctrl+Shift+Alt+T` | same | same | Type a name and press `Enter`. `Ctrl+U` clears the line, an empty name restores the title, `Esc` cancels |

Choose a column with `preset` in `[keybinds]`, and a key for [any other action](configuration.md#actions-without-a-default-key) there too. 

## Panes and tabs with single keys

`Ctrl+Shift+P` lists these keys at the bottom of the screen. Press one of them, or `Esc` to cancel. It does not matter whether `Ctrl+Shift` is still held.

| Key | Action |
|-----|--------|
| `R` / `D` | Split to the right / down |
| `Arrow` | Move to another pane |
| `S`, then `Arrow` | [Swap panes](#swap-panes) |
| `Z` | Zoom the pane |
| `E` | Give the panes equal sizes |
| `X` | Close the pane |
| `C` | New tab |
| `N` / `P` | Next / previous tab |
| `,` | Name the tab |

Press `Ctrl+Shift+P` twice to send it to the application. [Key tables](configuration.md#key-tables) explains how to change the prefix, add keys or turn the table off.

## Jump from a notification

`Ctrl+Shift+N` lists notifications across tabs, newest first. The number
after `P` identifies the source pane. Use the arrows or wheel to scroll
and press `Enter` on the first entry marked `>`, or click any visible
entry. If the destination tab is zoomed, the source pane takes the zoom.
Press `Esc` to dismiss the panel or `c` to clear the active pane's history.
In service mode, other panes appear only for the same login user.

## Search and history

Open search with `Ctrl+Shift+F`, type a query and press `Enter`. Each new
search starts with case-sensitive literal matching.

- `Ctrl+W` toggles `Whole word` in search. Matches cannot touch a Unicode word character on either side, including across soft wraps. History remembers this option. Outside search the key stays available to applications.
- `Ctrl+I` toggles case sensitivity. The bar shows `Ignore case` when enabled.
- `Ctrl+R` toggles regular expressions. For example, `Build[0-9]+` matches `Build42`.
- `Up` and `Down` recall queries and their options. Move past the newest query to restore the draft. Each pane keeps up to 50 entries in memory.
- After a match, use `n` and `Shift+N` for the next and previous results. Press `Esc` to exit.

Regular expressions run on logical lines joined across soft wraps.
They skip trailing spaces and zero-length matches. Regex and case-insensitive
searches report an error if a logical line exceeds 1 MiB of UTF-8.

## Copy with labels

`Ctrl+Shift+O` puts a label on each path, link, commit hash, address and
number of four or more digits in the focused pane. Type the label to copy
the text. Hold `Shift` on the last letter to paste it at the prompt too.
`Backspace` takes a letter back, `Esc` cancels. Links that wrap are copied
whole, and OSC 8 links by their target. Change the key with `hints` in
`[keybinds]`.

## Swap panes

Press `Ctrl+Shift+P`, then `S`, and choose a neighbor with an arrow within
four seconds. You may keep `Ctrl+Shift` held. Press `Esc` to cancel. The pane navigation keys also choose a direction, so the Vim
preset accepts `H/J/K/L`. Focus follows the moved pane and the split ratios stay fixed.
The defaults also leave `Alt+Shift+Arrow` available to applications in splits.

Focus and swap commands choose a pane sharing the requested edge. When
several panes touch it, the longest shared segment wins. Equal edges favor the most recently
focused pane, including even splits that differ by one pixel due to rounding.
Resize commands leave the split ratio unchanged while zoomed. At the outer edge
of the layout the command leaves the panes and focus in place.

Set `swap_pane` under `[keybinds]` to start with one key. Optional direct shortcuts `swap_left`, `swap_right`, `swap_up`
and `swap_down` are unbound by default. Remove any explicit bindings
such as `alt+shift+left` from older settings to release those keys.

```toml
[keybinds]
swap_pane = "alt+shift+s"
swap_right = "alt+shift+l"
```

## Virtual consoles

Hold `Ctrl+Alt` and press `F1` through `F12` to switch to the corresponding console. For `bcon@tty2`, press `Ctrl+Alt+F2`. [How to return to your previous screen or switch by command](installation.md#switching-consoles)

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

- Drag the gap between panes with the left mouse button. The blue guide previews the new divider. Release to resize or press `Esc` to cancel. Double-click to make that split even. These operations preserve keyboard focus and respect the minimum pane size.
- During a drag, three-finger swipes and pinch gestures cannot switch tabs or change the font size.
- Applications tracking pointer motion receive hover events over their own pane without taking keyboard focus. A drag stays with its starting pane through release.
- Drag a tab to a second underlined slot to move it there. Release outside the tab bar or press `Esc` to cancel the move. The tab you pressed stays focused.
- Set `mouse.hide_after_ms = 2000` to hide the pointer after two seconds without pointer input. A drag keeps it visible. Movement, a click or scrolling reveals it. The default is zero (disabled).
- Printable keys hide the pointer. Navigation and Ctrl, Alt or Super shortcuts leave it visible. Moving, clicking or scrolling reveals it. Set `mouse.hide_when_typing = false` to keep it visible.
- On the primary screen, drag to the top or bottom edge of the text area and pause to scroll through history. Move away from the edge to stop. Releasing the button copies the entire selection, including text outside the viewport.
- Click in the command line of a shell to move its cursor there. The shell must mark its prompts through OSC 133 A and B, or take clicks itself as Fish 4.1 does (`click_events`). Set `mouse.click_to_move = false` to disable it.
- `Ctrl+Left click` copies a detected URL without trailing punctuation or unmatched closing brackets. Explicit OSC 8 links are copied verbatim.
- Hold `Shift` and drag with the left button to select text. `Shift+Middle click` pastes. Both work even when the application uses the mouse. Set `mouse.paste_on_middle_click = false` to disable middle-click paste even with Shift.
- Hold `Ctrl+Alt` and drag to select a rectangle, for example one column of a table. Each row is copied as a line of its own. Add `Shift` when the application uses the mouse.
- Slide two fingers vertically to move through bcon's history pixel by pixel. After a flick the history keeps moving, slows down and stops on a whole row. Touch the pad, click or type to stop it. Flick again to add speed. If you rest your fingers before lifting them, the nearest row is aligned instead. Selection, search and copy mode keep whole-row steps. Set `touchpad.kinetic_scroll = false` to stop when you lift your fingers.
- High-resolution wheels move the history by pixels as well and complete the row when they rest.
- Half-page scrolling with the keyboard shows the way to the new position in 150 ms. Set `terminal.smooth_scroll = false` to jump at once.
- Applications that capture the mouse still receive discrete wheel events. Tilt the wheel or slide two fingers sideways to scroll horizontally. When a touchpad reports both axes at once, bcon ignores sideways motion no larger than the vertical motion.
- Swipe left or right with three fingers to switch bcon tabs. A short, quick flick is enough. Move back before lifting to cancel. A swipe that starts vertically does not switch tabs if it turns sideways.
- Double and triple clicks allow 400 ms between presses and small movements of up to half a row.
- Side buttons depend on the application. For example, a browser can use them for Back and Forward.

## Numeric keypad

Turn NumLock on to type digits or off to use the navigation keys. For example, `Ctrl+PageDown` on the keypad switches to the next tab with NumLock off.
On some keyboard layouts, holding Shift temporarily reverses NumLock.

Applications that request disambiguation or all-key reporting through the Kitty keyboard protocol receive distinct keypad codes and the Super modifier.

## Custom Keybinds

Multiple keys can be assigned to a single action in config:

```toml
[keybinds]
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
```

Punctuation such as `[`, `,` or `/` names the key that types it without `Shift` in your layout. Letters and digits name the key at that position on a US keyboard.

## Copy Mode Keys (Vim-like)

Enter copy mode with `Ctrl+Shift+Space` (default) to navigate and select text using keyboard.

| Key | Action |
|-----|--------|
| `h/j/k/l` | Move cursor. Left and right step over whole glyphs and across soft wraps. |
| `%` | Jump from a bracket to its matching partner across lines and scrollback (including Japanese brackets). |
| `w/b` | Move between whitespace-delimited words, including across lines and history. |
| `0/$` or `Home/End` | Line start/end |
| `g/G` | Top/bottom of buffer |
| `Ctrl+U/D` | Half a page up/down |
| `f`/`F` + character | Move to the next or previous occurrence of the character in the line |
| `t`/`T` + character | The same, stopping next to the character |
| `;`/`,` | Repeat the last `f`, `F`, `t` or `T` in the same or the opposite direction |
| `v` | Start/end selection |
| `V` | Start/end selection of whole lines, including the rows they wrap onto |
| `Ctrl+V` | Start/end selection of a rectangle. During a selection, `v`, `V` and `Ctrl+V` switch between the kinds. |
| `y` | Yank (copy) and exit |
| `/` | Search |
| `Esc` | Exit copy mode |
