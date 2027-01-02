# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- History keeps moving after a two-finger flick, slows down and stops on a whole row. Touching the pad, clicking or typing stops it. Set `touchpad.kinetic_scroll = false` to turn it off.
- Half-page scrolling with the keyboard shows the way to the new position. Set `terminal.smooth_scroll = false` to jump at once.
- High-resolution wheels move the history by pixels.
- `mouse.wheel_natural_scroll` reverses the wheel of mice.
- [Settings for pointing devices](docs/configuration.md#mouse-and-touchpad-settings): acceleration, left-handed use, scrolling distance, button scrolling and middle button emulation in `[mouse]`, and click, tap and drag behavior in the new `[touchpad]` section. They apply as soon as you save the file.
- `keyboard.numlock` turns Num Lock on or off at startup.
- `Ctrl+Shift+P` lists [single keys for panes and tabs](docs/keybinds.md#panes-and-tabs-with-single-keys): split, swap, zoom, close and more. An arrow still swaps panes.
- You can change these keys and add your own [key tables](docs/configuration.md#key-tables), which put actions behind a prefix for repeated or single use.
- Shortcuts accept `;`, `'`, `` ` ``, `,`, `.` and `/`.
- Click in the command line of a shell with OSC 133 marks to move its cursor there. Set `mouse.click_to_move = false` to disable it.
- Copy mode selects whole lines with `V` and finds a character in the line with `f`, `F`, `t` and `T`, repeated by `;` and `,`.
- A thin bar at the right edge shows the position while viewing scrollback. Set `appearance.scrollbar = false` to hide it.
- `appearance.inactive_pane_opacity` fades the panes without keyboard focus.
- The optional `history_file` binding saves the scrollback to a file and inserts its path, to open it in a pager or an editor.
- Optional bindings `equalize_splits` and `clear_history` give panes equal sizes and erase the scrollback of a pane.
- A notification reports commands that ran for five seconds or more in another pane, tab or console, with their result and time. The shell must support OSC 133. Set `notifications.command_finish = false` to turn it off.
- `keybinds.preset` selects the `default`, `vim` or `emacs` shortcuts, or `none`. A generated file contains this line instead of every shortcut, so it follows later changes to the defaults.
- `Ctrl+Shift+O` [labels the paths, links, hashes and numbers](docs/keybinds.md#copy-with-labels) on screen. Type a label to copy the text, with `Shift` to paste it too.
- Tabs can have a name of their own. Press `Ctrl+Shift+P`, then `,`. A digit in place of the comma switches to the tab with that number.
- Rectangular selection: drag with `Ctrl+Alt` held, or press `Ctrl+V` in copy mode.
- Kitty graphics accept Zstandard compressed pixels (`o=s`) and the planar filter (`o=p`), which upcoming versions of kitty's tools use. They decode faster than PNG.
- Octants, separated blocks, diagonals and the other block symbols from Symbols for Legacy Computing (U+1CC21-1CEAF, U+1FB68-1FBEF) are drawn without a font, as in kitty and Ghostty. So are kitty's branch symbols for commit graphs (U+F5D0-F60D).

### Changed

Files from 1.x keep working. See [Upgrading from 1.x](docs/configuration.md#upgrading-from-1x) for settings with a new name and for lines that restore the old defaults.

- New panes and tabs start in the directory of the shell, also while it runs a program. This applies when a regular user starts bcon. Set `terminal.inherit_cwd = false` for the home directory.
- Closing a tab with several panes asks first. Press the key again to close it. Set `terminal.confirm_close_tab = false` to close at once.
- The pointer hides while you type, until it moves. Set `mouse.hide_when_typing = false` to keep it visible.
- `Ctrl+Shift+PageUp` and `Ctrl+Shift+PageDown` go to the previous and next shell prompt or mark. Without any in the history, the application receives the keys.
- A shortcut you configure takes its key away from the action that had it by default. Previously both stayed and the first one in an internal order won.
- The labels of `Ctrl+Shift+O` replace the numbered list of `copy_url`. A key set for `copy_url` opens them.
- `tap_to_click`, `natural_scroll` and `disable_while_typing` moved from `[mouse]` to `[touchpad]`. The old place still works.
- Without a configured `font.size`, text is larger on high-resolution displays: 24 px on 4K and 32 px on 5K. It stays at 16 px up to 1440p and follows the monitor when you switch displays. Set `font.size = 16` to keep the old size.
- Underlines leave a gap around descenders such as g and y, so double and curly underlines no longer cross the letters. Japanese, Chinese and Korean text keeps a continuous line.
- Icons from the Mono variants of Nerd Fonts use the blank cell after them and appear at the usual size. Automatic detection prefers the other variants.
- Dim text is easier to read. It keeps two thirds of its contrast instead of half, similar to kitty and Alacritty.
- The shades ░▒▓ are evenly spaced. On black, ░ was much too bright.
- Rounded Powerline separators have sharper edges.
- `natural_scroll` applies to touchpads only, as documented. If you relied on it for a mouse, also set `mouse.wheel_natural_scroll = true`.
- A short, quick three-finger flick switches tabs. Moving back before lifting cancels the switch.
- Double and triple clicks allow 400 ms between presses, up from 300 ms, and small movements across cell borders.
- Text being composed and its candidates appear in the same frame.
- Scrolling history by pixels redraws only the part that comes into view. Without a GPU, colorful and mixed-script text now scrolls much more smoothly.
- Screens full of emoji, kanji or Hangul that have not been shown before appear with a shorter pause. bcon prepares them on several CPU cores, and each emoji takes about half the time.
- Full-screen redraws take less CPU time: less than half for Japanese, half for emoji and a third less for plain text, ligatures and borders.
- Output of full-screen programs is processed faster: about 45% for top, 30% for Emacs and 8 to 16% for Neovim, Vim, tmux, less and the shell.
- Large images and long output arrive faster. In a virtual machine, a photo sent over the terminal takes about half the time.
- bcon appears sooner after you start it as a regular user, in less than half the time with a USB mouse. Each USB mouse delayed the first screen by over 50 ms. Returning from another console no longer waits for them either.
- PNG images decode up to twice as fast and zlib compressed Kitty images about three times as fast. Large images appear sooner.
- Scrolling history with two fingers, coasting and half-page steps move evenly from frame to frame, without a stutter when the fingers leave the touchpad.
- Large images shown at less than an eighth of their size keep fine lines and smooth edges.
- When another program uses up the memory, bcon itself stays in memory and the first key after a pause appears sooner. This applies when bcon runs as root, as the systemd service does.
- While output keeps the screen changing, frames are drawn shortly before the refresh and include newer input. This also works while a still image is on screen.

### Fixed

- Changing the width of a pane while a shell waits for input no longer repeats the prompt or erases a line of the output above it.
- Mouse and key reports end with the program that turned them on. If a program was killed or an SSH connection broke, moving the mouse no longer types characters at the prompt, and the cursor comes back.
- Arrows and other ligatures that a font draws in pieces, such as `->` and `=>` in Fira Code, no longer show a gap between the cells.
- Quadrants, shades and rounded Powerline separators keep their shape below a block cursor.
- Leaving a console within a fraction of a second after returning to it no longer hands over the display too early, which could stop the program on the other console from starting.
- The last line of a program that exits right after writing it is no longer lost now and then.
- Programs that fall behind stop soon after a held key is released instead of working through the queued repeats.
- Scrolling history with two fingers no longer jerks back and forth while the program sends synchronized updates.
- Sixel images move with the text when a program inserts or deletes lines.
- Translucent shapes and images over a video no longer let too much of the video through.
- Emoji fonts with bitmaps in several sizes use a sharper one, and fonts whose first palette is not at the start of the color table show the right colors.
- On displays with a variable refresh rate, drivers that cannot turn it on while running keep the separate layer for images and video.
- Kitty graphics: `q` in a later chunk silences the replies.
- Widening a pane no longer extends the background of a link at the end of a line.
- Kitty graphics: images with a pixel offset (`X`, `Y`) stay inside the cells given by `c` and `r`. A source rectangle outside the image draws nothing. Temporary files outside `/tmp` are shown, as with another `TMPDIR`.
- Kitty animations: a frame number past the end adds a frame and the reply names it. Successful `a=a` commands no longer send a reply that could end up in the shell.
- An unknown `--backend` value is reported in the log.
- Kitty keyboard: programs that ask for every key learn whether Caps Lock and Num Lock are on. Menu, Pause, Print Screen, Scroll Lock and F13 to F35 are reported.
- A list of single keys that was open when you switched to another console no longer takes the first key after you return.
- In split panes, parts of glyphs that reach out of their cell, such as circled digits at the left edge and stacked accents on the first line, no longer stay on screen after the text is erased.
- A wrapped command stays one line after moving through it in bash or fish. Copying it no longer adds a line break, and a click on its first row moves the cursor again.
- Inserting, deleting or scrolling rows below a wrapped line no longer joins it with the line that takes the place of its rest.
- The output of the last command can still be copied after the window became narrower than its last line.
- `CSI u` without a saved cursor goes to the top left, and `CSI s` and `CSI u` also save and restore colors, as in xterm and kitty.
- Smaller differences from xterm: `CSI e` ignores the scroll region, `CSI 1 K` and `CSI 1 J` keep a pending line wrap, and a rectangle that starts outside the screen changes nothing.
- Kitty keyboard: releasing a digit or operator on the keypad is reported.
- On screens wider than 223 cells, a click beyond that column no longer acts on column 223 in programs that use the oldest mouse format.
- Closing a pane gives its programs up to 30 seconds to save their work. They were killed after half a second.
- With shared logins, the last login and the message of the day no longer go missing from the pane.
- On systems with SELinux, `history_file` works, and bcon may lock its memory and use real-time priority. The policy denied both.
- The login screen shows `\a` (addresses of the network interfaces) and colors such as `\e{red}` from `/etc/issue`, as on openSUSE Tumbleweed.
- Waking from sleep sets up the display only once.
- A final release replaces an installed prerelease `.deb`.
- With several tabs or split panes, typing and a blinking cursor no longer copy the whole screen, and scrolling output no longer draws every row again.
- Text over the terminal fits at large font sizes: confirmations and key hints in notifications, the progress bar, the notification panel, and letters such as `g` and `y` in tab names. Tab names may take 20 columns.
- The cursor no longer shows on top of the key list and notifications, and the candidate window hides with the text being converted while you look at the history.
- A wrapped line that a program shortens no longer runs on into the next line when copied, saved or resized.
- The search bar and the copy mode status move to the top of the screen when they would cover the current match or the copy cursor.
- `Ctrl+Backspace` sends `^H` (0x08), as in xterm, kitty, foot and Ghostty, so that programs can tell it from `Backspace`.

## [1.12.1] - 2026-12-30

### NixOS support

Thank you to [@ChaosTheChaotic](https://github.com/ChaosTheChaotic) for contributing the Nix flake, package, NixOS module and build checks in [#148](https://github.com/sanohiro/bcon/pull/148).

The module starts bcon on `tty2` by default. Set `programs.bcon.ttys` to choose other consoles. If bcon fails to start three times in three minutes, the console falls back to a standard login prompt. See the installation guide in [English](https://github.com/sanohiro/bcon/blob/v1.12.1/docs/installation.md) or [Japanese](https://github.com/sanohiro/bcon/blob/v1.12.1/docs/installation.ja.md).

### Dependency update

Thank you to [@vroby65](https://github.com/vroby65) for reporting [RUSTSEC-2026-0097](https://rustsec.org/advisories/RUSTSEC-2026-0097.html) and updating the locked version of `rand` from 0.8.5 to 0.8.6 in [#149](https://github.com/sanohiro/bcon/pull/149). The conditions described in the advisory have not been confirmed in bcon.

## [1.12.0] - 2026-12-27

bcon 1.12.0 improves small text and reduces the memory needed for long terminal histories. On a 200-column terminal, a line of colored Japanese text in scrollback now takes 576 bytes, down from 9,911 bytes in our [ARM64 measurements](https://github.com/sanohiro/bcon/blob/v1.12.0/docs/performance.md#december-22-2026-memory-of-history-fonts-and-shaders).

- Small Japanese characters have clearer stroke spacing. Box drawing, emoji and programming ligatures keep their shape across more font styles.
- Copy mode preserves selections across scrolling and resizing. The copy shortcut includes off-screen text.
- New guides cover experimental Fcitx5 input for [Chinese](https://github.com/sanohiro/bcon/blob/v1.12.0/docs/chinese.md) and [Korean](https://github.com/sanohiro/bcon/blob/v1.12.0/docs/korean.md).
- If you use `bcon@.service`, install the updated unit and restart it after logging out, or reboot. The previous unit limited the capabilities available to login shells even when running commands with `sudo`.

<details>
<summary>Full list of changes</summary>

### Added

- Diagonal blocks U+1FB3C through U+1FB67 render on the cell grid even if no installed font contains them.
- Sextant block characters (U+1FB00 through U+1FB3B) render directly on the cell grid, including under a block cursor, even when the font lacks them.

### Changed

- Missing characters share a compact index across font styles. Clearing a large search releases the match index while the search bar is still open.
- Package builders without pseudo-terminals can run `cargo test --locked -- --skip requires_pty_`. Parser, layout and image tests no longer start a login shell.
- Japanese monospace fonts and automatically selected Japanese fallbacks use matching native bold faces when available. Variable fonts can use named instances with multiple axes for both shaping and rendering. This keeps the width and weight of faces such as Recursive and Inconsolata consistent.
- Small Mincho and Gothic text keeps more space between crowded horizontal strokes. Thin strokes in bold kanji stay visible. Small letters, digits and punctuation have more even curves and diagonals.
- With light hinting and grayscale rendering, thin Mincho horizontals stay clearer and tight kana curves have more even weight. Some dense kanji keep a more even lower edge or gain space between their left and right parts.
- In grayscale mode, colored text on bright backgrounds retains more of its color at the edges.

- At 14–18 px with light hinting and grayscale rendering, small Japanese curves and voicing marks are clearer in CJK fallback and Japanese monospace primary fonts. Crowded kanji strokes are easier to distinguish in regular and native bold text. At 12–13 px, more regular-weight kanji gain space between strokes while keeping the bottom edge fixed. With ExtraBold and Black variable fonts, synthetic bold and bold italic keep more space inside small Japanese characters.
- Nerd Font icons leave adjacent text visible, including in bold and italic runs. Progress bar segments with matching Nerd Font glyph names join across cells.
- Native bold and italic programming fonts can display fixed-width operator ligatures. The renderer respects cursor, selection, search and style boundaries.
- Color emoji use area-weighted sampling when reduced to narrow cells. Powerline outline separators reuse cached coverage.
- At 12–32 px with light hinting and grayscale rendering, dark letters, numbers and punctuation keep more consistent stroke weight on light backgrounds.
- At 12–13 px in grayscale, dense bold italic Han characters in faces with thin horizontal strokes have clearer gaps between strokes.
- When the preferred emoji font lacks a joined emoji or flag, bcon tries other installed color emoji fonts before showing a single component.
- Searching history uses less memory. Typing in the search bar avoids redrawing the pane when there are no highlights to clear.
- History takes far less memory. Lines with colored Japanese text, box characters, links or colored backgrounds shrink from about 10 KB to 0.5 KB at 200 columns, and so do lines already shown on screen. Such output is also processed faster.
- The color emoji font is no longer copied into memory, and shader compiler data is released after startup. Together this saves about 18 MB with Mesa and Noto Color Emoji.
- Punctuation shortcuts follow the symbol printed on the key. `Ctrl+Plus`, `Ctrl+Minus` and the vim preset's split now work on JIS, German, UK and other layouts, and `Ctrl+^` on JIS reaches the application.
- One-cell symbols that a Japanese font draws two cells wide, such as `①` and `※`, shrink to their cell unless a blank follows.
- Dim text blends toward its background, so it stays fainter than normal text on light themes.
- A Sixel color register that is redefined no longer recolors pixels already painted. Images from `img2sixel -I` show the right colors.
- Triple-click selects the whole wrapped line. Double-click stops at a full-width space.
- `bcon@.service` no longer limits capabilities. Login shells inherited the limit, so even `sudo` could not run `ping`, `ip`, `nft` or `chroot`. Install the new unit and restart the service or reboot to apply it.

### Fixed

- Split panes and tabs can start the same shell as the first pane when `SHELL` or its entry in `PATH` is relative.
- When a held key starts repeating outside an IME composition, applications using Kitty keyboard events receive a press before repeats and a matching release.
- Erasing a line of ASCII text clears strokes extending into adjacent rows, including tall vertical bars in Consolas.
- Kitty feature queries can check another transfer medium between image chunks. A new image ID replaces an interrupted transfer even when the header starts with `m` or omits the default action.
- At the image limit, a clear or replacement followed by more output in the same read no longer causes bcon to discard a visible image while unused images remain. Resending an image removes its old dependent placements.
- Disabling notifications discards unfinished OSC 99 messages. Standalone messages leave pending chunks intact, and title and body limits apply across chunks without splitting UTF-8 characters.
- The copy shortcut includes off-screen text just like `y` in copy mode. Existing selections survive entering copy mode and resizing, and half-page navigation works in a one-row pane.
- Deleting a Kitty image placement now removes its dependent placements before the next command, so it can release unused pixels and avoid evicting a visible image. Moving a parent restores negative offsets that were clipped at the top or left edge.
- Wide Hangul fallback characters sit closer to the center of their columns on roomy grids. Fonts with unusually low ascenders such as Nimbus Mono PS make better use of the space above and below each line.
- Combining accents in bold and italic text follow the base letter in the main font, including under the block cursor. In grayscale, detached accents on tall letters such as ΐ can fit inside the row without moving the baseline.
- On virtual displays, bcon presents the first terminal screen again after a resolution change or when the first modeset contains terminal output. This lets an idle terminal recover from a missed startup frame.
- Strikethrough now continues across generated box lines, block elements and Powerline separators. Overlines remain visible over block and Powerline backgrounds.

#### Stability

- Selecting text in history after an alternate-screen application ran at a different width, or searching a row with U+17D8 near its end, could abort bcon.
- Logging out with several tabs open could abort the login console.
- Connecting a mouse or touchpad whose name is not valid UTF-8 no longer aborts bcon. The kernel can cut a long Japanese name inside a character.
- Overwriting a font in your own font directory while bcon uses it no longer ends the terminal. This already covered the emoji font and now covers CJK, symbol, bold, italic and fallback fonts.
- A program that closes its terminal but keeps running no longer uses a full CPU core while bcon is on another VT.
- When seatd stops while bcon is on another VT, bcon exits as it does in the foreground instead of using a full CPU core.

#### Output and history

- Copy mode keeps the search bar open when there are no matches, so you can correct the query. Resizing a pane during a search preserves pending jumps and navigation keys.
- History lines return to compact storage after checking links, navigating in copy mode, following new output or shrinking a pane.
- Long selections keep both ends when scrolling through the middle or resizing the pane.
- Closing the other pane while zoomed no longer leaves the remaining pane stuck in zoom mode.
- Lines that scroll out of a region starting at the top of the screen now enter history. Progress bars and inline terminal interfaces with fixed bottom rows lost them.
- Without root, splits and tabs start the same shell as the first pane, taken from `$SHELL` or else the account. The first pane also inherits its directory to splits and copies its path when the two differ.
- Squeezing a pane to one column, for example with a much larger font, no longer removes every wide character from its history.
- Widening a pane no longer erases zsh output that had no trailing newline.
- Bytes that cannot start a UTF-8 character appear as `�` instead of vanishing, and a truncated character no longer swallows the newline or escape sequence after it.
- Selections, search matches and copied text stay on their text while the view or output scrolls.
- A selection made before copy mode stays on its text when the copy cursor scrolls. Copying no longer returns an older mouse selection instead of the highlighted one.
- Searching for a single character while output discards old history no longer counts some matches twice.
- A status query canceled after `ESC` no longer sends a reply.

#### Rendering

- Box lines span both cells when requested with OSC 66, including under a block cursor. Blinking block characters keep their background when the foreground disappears.
- Heavy, double and mixed box lines now meet at consistent positions across cells, including under the cursor.
- Opposite block characters now share the same pixel boundary. Bar graphs keep their edge strokes under the block cursor.
- The cursor stays inside the pane while waiting for text to wrap. A block cursor covers the entire wide character at the right edge.
- Translucent highlights blend with images underneath them. Box corners no longer miss their outermost pixel.
- The hardware mouse pointer turns with the display.
- Cell backgrounds no longer hide undercurls, and underlines are no longer cut by descenders or kanji.
- Heavy and double box lines join between cells without gaps. Shade blocks blend with the cell background.
- The character under a block cursor keeps its shape for box drawing, icons and emoji.
- Accents on capital letters no longer leave specks in the row above or above the first row, and are no longer clipped by edits or scrolling there.
- Changing the font size after scrolling no longer leaves a strip of old text below the last row.
- Emoji edges no longer darken, and small emoji are smoother.
- Vector color emoji (COLR fonts such as Noto-COLRv1, the Fedora default) keep their relative size and position. `🔸` was drawn as large as `🔶`.
- A character drawn with a fallback font keeps the same typeface in bold and italic.
- Night light, ICC and HDR settings of a desktop on another virtual terminal no longer tint bcon.
- In split panes, the cursor and input method popup no longer jump while an application is halfway through a synchronized update.
- Reloading the configuration updates colors in existing panes and applies new repeat and pointer settings to connected devices.
- The login banner shows IP addresses for the `\4` and `\6` codes that openSUSE writes.

#### Input

- With `modifyOtherKeys` set to 2, typing shifted letters and punctuation once again sends the printed character.
- Text committed by the input method arrives in the order it was typed.
- Keys typed just as fcitx5 stops responding also keep their order.
- Japanese input works in programs with long Japanese file names. A name cut inside a character disabled it.
- A custom XKB key that types 64 bytes or more sends exactly its text.
- Japanese input returns after fcitx5 exits, with any number of panes, and works in pipelines such as `history | fzf` whose first process has ended.
- A Shift held for a local shortcut or the mouse no longer toggles the input method. The `Ctrl+Shift+J` toggle resets at logout.
- Dead keys and Compose sequences work in applications that use the Kitty keyboard protocol. Several modified keys, including `Ctrl+Shift+Tab`, `Ctrl+Alt` combinations and JIS and ISO keys, send their expected codes.
- Uncommenting `[terminal]` in a configuration generated with the `japanese` preset no longer breaks the file.

#### Images

- Composing translucent Kitty animation frames no longer turns bright pixels dark. Repeated faint layers now accumulate equally on upload and frame copy.
- Sixel images keep their declared background even when the raster contains no painted pixels.
- Programs that transmit many images in one batch no longer lose the newest ones, and an interrupted transfer no longer blocks later images.
- Deleting visible Kitty images keeps those in scrollback.
- A temporary Kitty image that cannot be deleted after reading is displayed instead of dropped.
- Placing a Kitty image that does not fit a one-row alternate screen or scroll region repaints the pane at once. The text scrolled away but the old row stayed visible until the next output.

### Performance

- Text output stays on the fast path while images remain in history.
- Large Kitty images sent directly are decoded without blocking input.
- History rows release temporary memory after they are viewed, searched or copied.
- Glyph lookups take less time per frame.

</details>

## [1.11.0] - 2026-12-20

bcon 1.11.0 lets you rearrange running shells without restarting them. Drag tabs to reorder them, drag a divider to resize a split, or double-click it to restore equal sizes. Optional shortcuts let you move a pane into its own tab or join it to a neighboring tab.

### Kitty graphics contributions

Thank you to @ChaosTheChaotic for sharing two fixes they had been using locally for months.

- [#83](https://github.com/sanohiro/bcon/pull/83) removes visible seams between adjacent Unicode placeholder tiles by drawing them together. Rendering a 26-column, 6-row test image took 6 quads instead of 156.
- [#84](https://github.com/sanohiro/bcon/pull/84) keeps images placed with `C=1` attached to their text as it scrolls. Placing the image still leaves the cursor in place.

### Other highlights

- Large bursts of output below a fixed header appear sooner. See the [performance measurements](https://github.com/sanohiro/bcon/blob/v1.11.0/docs/performance.md) for results and input latency trade-offs.
- Press Ctrl+W in search to match whole words. Selecting either half of a wide character now copies the full character.
- Closing the active tab returns you to the most recently used tab. A bell in a background tab marks it with an amber underline.
- Pasting now replaces control characters other than tabs and line breaks with spaces, including in bracketed paste mode.

<details>
<summary>Full list of changes</summary>

### Added

- Support FbTerm indexed foreground, background and palette settings alongside standard SGR. Parse fixed-length Linux console palette changes and resets without consuming subsequent text.

- Support VTE progress properties over OSC 666 and conditional newlines before shell prompts with OSC 133 L.
- Answer DEC display extent, terminal state and device status requests without scheduling a frame.

- Support backward horizontal and vertical positioning, VT terminal parameter reports, rxvt private mode toggles, foreground and background color aliases, and cell metrics queries.
- Support UTF-8 mouse coordinates and DEC application keypad input. Applications can control scrollback following within the user's input preferences.

- Report common text attributes in a rectangle, and support DEC rectangular fill, copy, erase, selective erase and attribute changes.
- Report and restore cursor position, pending wrap, DEC attributes and supported character sets. Answer status requests for attribute extent, screen height and modifyOtherKeys.
- Insert and delete columns within scrolling margins, shift text horizontally, and support DEC back and forward index controls.

- Save and restore text attributes and palettes with xterm controls, including selected attributes, numbered palettes and palette and title stack reports.
- Report and restore tab stops, save more DEC private modes individually, and answer DEC printer and locator status requests.
- Support legacy Backspace mode (DECBKM) and querying, disabling and resetting modifyOtherKeys.

- Support X10 press-only mouse tracking (DECSET 9) and XTGETTCAP queries for 70 modified navigation key combinations.
- Accept OSC 777 desktop notifications and Kitty shell working directory reports through OSC 7.

- Jump between matching brackets with `%` in copy mode, including nested pairs in scrollback and Japanese brackets.
- Accept literal absolute paths in OSC 7 and quoted or unquoted OSC 9;9 working directory reports for the copy-path fallback.
- Support application control of key repeat (DECARM) and legacy Delete reporting (private mode 1037), including mode queries and save/restore.
- Reorder tabs by dragging or with the optional `move_tab_left` and `move_tab_right` bindings.
- Detach a running pane into a new tab or join a single-pane tab to the left neighbor with the optional `detach_pane`, `join_tab_right` and `join_tab_down` bindings.
- Switch the focused split between horizontal and vertical layouts with the optional `toggle_split_orientation` binding.
- Hide the pointer after a configurable idle interval with `mouse.hide_after_ms` (disabled by default).
- Render joined emoji in tab titles with the configured emoji font. Mark clipped tab titles with an ellipsis and keep grapheme clusters intact when shortening labels and notifications.
- Drag a pane divider to preview a new split, release to apply, press Escape to cancel or double-click to restore equal sizes.
- Show directional resize cursors on pane dividers and support OSC 22 `ew-resize` and `ns-resize` pointers.
- Switch between recently focused panes in the current tab with the optional `toggle_last_pane` binding.
- Scroll horizontally or vertically over the tab bar to switch tabs, stopping at the first and last tabs.
- Navigate OSC 1337 SetMark cursor-line bookmarks using the existing previous and next prompt bindings.
- Set and clear horizontal tab stops with CTC and restore eight-column spacing with DECST8C.
- Recognize legacy synchronized output delimiters `DCS = 1 s ST` and `DCS = 2 s ST` alongside DEC mode 2026.
- Toggle Unicode whole-word matching with Ctrl+W in search. Optional actions can copy the working directory (including OSC 7 and OSC 1337 CurrentDir reports), paste as a single line, or switch to the last tab.
- Configure multiline paste confirmation, middle-click paste and automatic scrolling on input. Existing defaults are unchanged.
- Copy visible links with the optional `copy_url` shortcut. Configure double-click selection with `mouse.word_delimiters` and `mouse.select_quoted`, and hide the pointer with `mouse.hide_when_typing`.
- Report pane visibility with CSI ? 998 n and DEC mode 2033. Support selection colors (OSC 17, 19, 117 and 119) and one- or two-cell widths for a single grapheme (OSC 66).
- Translate vertical wheel steps into cursor keys when an alternate-screen application enables DEC mode 1007 without mouse reporting.

- Sixel applications can share color registers across images in the same terminal with `CSI ? 1070 l`. Use `CSI ? 1070 h` to restore the default private palette.

### Changed

- Coalesce queued output inside scroll margins and draw large scrolling regions directly when most rows change.

- Skip background scans for compact foreground-only text in the grid and scrollback. Start underline rendering at the first underline or hyperlink found in the background pass.
- Avoid redrawing text and indexed images for equivalent palette overrides while preserving them across configuration reloads.

- Mark a background tab with an amber underline on a visual bell until selected. Bells on the current tab still flash the screen.
- Replace pasted control characters other than tabs and line breaks with spaces in plain and bracketed paste.
- Read OSC titles, links and other text payloads without allocating a parameter for every embedded semicolon.
- Stop preliminary DRM device checks at the first suitable monitor and defer EDID reads to display setup.
- Reuse the retained framebuffer when reconnecting a display at the same size. Share the screen copy shader across size changes.
- Skip separate blink wakeups for hidden or steady cursors and panes without blinking text.
- Wake the main loop when IME setup or screenshot saving completes. Skip idle IME socket reads and share one wakeup across queued events while preserving input order.
- Avoid repaints for Kitty frame edits outside all visible crops, transparent blends, identical pixel writes and repeated placement of the same numbered overlay at the end of the placement list.
- Keep direct video scanout and early texture uploads available when other image placements are entirely in scrollback.
- Reduce glyph texture transfers when new text or emoji wraps from the end of one atlas row to the start of the next.
- Scroll overflowing tab bars only far enough to show the active tab. Skip hidden titles when the visible range is independent of title widths.

- Filter reduced images independently on each axis in GLES, up to an 8×8 texel footprint.
- Combine queued DRM change notifications for the active card and ignore changes known to come from a different device.
- Holding a tab navigation shortcut stops at the first or last tab. Press it again to wrap.
- Reverse direction in a tab bar, notification list or URL picker without losing the first wheel step to a previous partial step.
- Closing the active tab returns to the most recently used open tab, including when its last shell exits.
- Reuse split rectangles and dividers across redraws. Prefer the most recently focused neighbor when shared edges are equal.
- Reuse multiple matching image textures within a frame under the existing cache limits. Batch background clears across disjoint rows.
- Avoid redundant frames at scrollback and selection boundaries. Compute a copy-mode half-page move in one step.

- Reuse LCD text shader uniforms until the viewport, rotation or rendering settings change.

- Restore software pointer damage per back buffer on stable text screens. Skip empty image passes and off-pane quads before normal texture uploads.

- Skip pane redraws when navigation has no target, resizing cannot change the split, or zoom has only one pane.

- Skip redraws for hidden text cursor movement, stationary Kitty animations and completed searches in hidden panes. Defer GPU work while the only visible pane holds a synchronized update.
- Reuse hardware pointer shapes across OSC 22 changes and skip exporting input fences that KMS cannot use.
- Transfer only the changed region of a Kitty image when the GL texture or retired KMS buffer is one or two edits behind. On OpenGL ES 3 and retired KMS buffers, transfer distant edits separately when that saves at least 512 KiB.
- Reuse retired KMS buffers for alternating images and skip repeated attempts to display unchanged transparent pixels on opaque planes.
- Wake the event loop when a Kitty file transfer finishes, preserving command order and the existing timeout.
- Skip cursor updates within the same display pixel, including motion against the screen edge.

### Fixed

- Keep the service username prompt alive on `Ctrl+C` and `Ctrl+\`. Honor `LOGIN_PLAIN_PROMPT` and offer a manual retry when login is unavailable.
- Select one main login banner, merge same-named issue fragments by directory priority and expand os-release fields independently in each file.

- Leave the launching shell's terminal settings untouched when libseat and evdev handle input, even if bcon is killed.
- Let systemd recover from repeated rapid login child failures while keeping normal logouts in the same process.
- Keep draining terminal output between EGL recovery attempts so applications can continue writing while the display is unavailable.

- Start the console after systemd's VT setup and recover through getty when the automatic VT provider is missing. Respect masked providers.
- Retry system XKB settings when a configured keyboard layout fails to compile.
- Retry the first busy frame after one refresh interval when available, keeping the longer backoff for repeated failures.
- Skip non-desktop DRM outputs such as VR headsets during monitor selection and hotplug.

- Keep mouse clicks on scrollback local and adjust cell and pixel reports for the visible portion of the live screen. A drag released over history ends at its last live position.
- Show static segments for indeterminate progress instead of a percentage.
- Recognize mixed-case links, FTP, FTPS, SFTP and local file paths with a file scheme. Exclude unmatched brackets and avoid listing embedded URLs twice.

- Wait for a complete string terminator before answering OSC and DCS queries. Cancelled queries no longer send stray replies or apply partial changes.
- Keep selective erase protection independent of saved SGR styles. Ignore multi-parameter mouse sequences that previously scrolled the screen or deleted lines.

- Keep copy-mode movement on whole characters and follow words across wrapped lines and scrollback.
- Preserve narrow characters when an emoji selector cannot fit, and resize trailing erase backgrounds without wrapping blank padding into new lines.
- Keep Sixel images visible during Kitty graphics deletion and round Sixel RGB percentages and grayscale lightness to the nearest channel value.
- Parse file URI paths without query strings or fragments and keep ConEmu commands from generating spurious notifications.

- Keep Sixel and anonymous Kitty graphics visible when a Kitty transmission claims the same image ID.
- Send CRLF for legacy Return and keypad Enter when an application enables newline mode (CSI 20 h).
- Reject configuration FIFOs without waiting for a writer, preserving the current settings on reload.
- Keep NOTIFY_SOCKET out of terminal sessions and send STOPPING=1 on orderly shutdown after readiness, including for abstract Unix sockets.
- Recompute the rollback mode and rotation when a second monitor makes the original display profile ambiguous.
- Keep duplicate DRM timings with different driver labels from crowding out recovery options.
- Wait for a direct config write to close before reloading and recheck settings after a file watcher queue overflow.
- Prevent small scheduling delays from accumulating during Kitty animation playback.
- Reject incomplete CTA data when reporting HDR support and decode the display's desired luminance range.
- Prevent swipe and pinch gestures during a drag from changing tabs or font size.
- Keep fully transparent pixels from tinting adjacent colors during image scaling.
- Pause animations placed beyond the right edge until a placement comes back into view.
- Keep extra mouse buttons and wheel reports in the original pane during a drag across a split.
- Start a fresh selection after a triple click, another button press or dragging out of a cell and back.
- Keep the original pane's pointer shape during a drag and use the default pointer over modal controls.
- Ignore three-finger swipes that start vertically before turning sideways.
- Keep mouse reports out of the application while the URL picker is open. Scroll through pages and keep the picker open at either end.
- Setting `keyboard.repeat_rate = 0` disables repeat. Navigation and Ctrl, Alt or Super shortcuts keep the pointer visible with `mouse.hide_when_typing`.
- Keep search, IME composition, copy status and notification controls above the tab strip. Match notification clicks and page steps to the visible rows.
- Keep the selected IME candidate visible when a large font leaves too little room for the entire page.
- Hide the pointer when the last pointing device disconnects and show it again on reconnect.
- Deliver hover reports to the pane under the pointer, ignore divider clicks and keep drags with their original application.
- Reveal the pointer on scroll after typing and preserve split ratios during zoom.
- Restore focus to the most recently used pane in the expanding split when closing a pane.
- Keep tabs visible and clickable when long titles overflow the screen, and account for wide characters in tab widths.
- Keep pointer activity on the tab bar out of terminal applications while preserving drag releases.
- Preserve Super-modified application keys when a shorter terminal binding exists. A held key no longer triggers a different configured shortcut when modifiers change.
- Report the first mouse position after tracking or encoding changes and avoid duplicate SGR pixel motion reports.

- Keep directional pane focus and swaps on adjacent edges, including asymmetric splits.
- Discard stale high-resolution wheel fractions after more than 500 ms of wheel inactivity.

- Preserve overlapping named Kitty images at the same z-index and draw lower IDs first so transparent pixels and layer deletion reveal the image underneath.

- Keep held shortcuts from repeatedly taking screenshots, resetting terminal modes, toggling mute or zoom, copying, or reopening copy and search modes.
- Start relative mouse motion at the visible cursor position after an absolute device reports a point outside the display.

- Keep scaled Kitty crops free of neighboring pixels and preserve offset image strips when scrolling.
- Preserve translucent emoji edges during scaling and use high precision for image, emoji and UI coordinates.
- Include keyboard modifiers in application mouse reports and forward Ctrl+click outside links when tracking is active.

- Preserve following characters in insert mode and clear covered Sixel pixels when a presentation selector widens a glyph.
- Ignore REP before the first printed character at startup or after a full reset.
- Move scrolling Sixel pixels with inserted and deleted characters. Preserve the erase background when edits split a wide character.
- Delete only the requested Kitty animation frame, preserving the other frames and their timing.
- Ask again if the clipboard, foreground process group or bracketed paste mode changes during paste confirmation.
- Avoid redrawing for tab navigation that stays on the same tab and for keyboard paste with no local visual change.
- Preserve the unaffected parts of scrolling Sixel images when writing or erasing text.

- Preserve Kitty images during text edits and partial erases. Clip scrolling images at vertical margins and keep separate negative-z images on the same row.
- Keep Sixel images outside a partial line erase intact.
- Preserve the aspect ratio of non-square emoji bitmaps.
- Avoid unnecessary display recovery when logind revokes DRM master during a VT switch. Permission errors while the seat remains active still trigger a retry.
- Selecting from the second cell of a wide character now highlights and copies the whole character, including in scrollback.

</details>

## [1.10.0] - 2026-12-18

bcon 1.10.0 improves console login, input and display recovery. Two defaults change in this release. Text uses grayscale antialiasing, and manual launches keep the current resolution. See the settings below to keep the previous behavior.

### Added

- Share the service login across tabs and splits automatically on supported systems. The last pane closes the login.
- Compose Japanese with Fcitx5 in search. Paste into the search field without sending the clipboard to the running program.
- Two optional settings under `[terminal]` default to `false`. Use `inherit_cwd` for new rootless tabs and splits to follow the local foreground shell. Use `confirm_close_tab` to require a second shortcut before closing several panes at once.

### Changed

- Overlap GPU and input initialization at startup and present terminal content on the first modeset.
- Text now uses grayscale antialiasing by default to avoid colored edges on scaled displays. Set `render_mode = "lcd"` under `[font]` to keep LCD subpixel rendering. The default font size remains 16 px.
- Manual launches now keep the active resolution unless configured otherwise. The login service still uses `auto`. To keep automatic selection for manual launches, set `resolution = "auto"` under `[display]`.

### Fixed

- Restore idle virtual displays after VT switches and output recovery. Prevent missing or duplicated rows during scrolling on virgl, including on Parallels.
- Correct Kitty Graphics virtual placements used by Yazi previews and improve keyboard text reporting. See the [application compatibility guide](https://github.com/sanohiro/bcon/blob/v1.10.0/docs/kitty-compatibility.md) for tested commands.
- Keep hardware pointer movement responsive during continuous terminal output. Preserve complete wheel steps split into small increments and accumulate fractional scrolls in the notification panel.
- End mouse drags at the last reported position when the display or input focus is lost. Keep partial scrolls, clicks and touchpad gestures from carrying over to another target.
- Fall back to a software pointer if the display driver stops accepting cursor updates.
- Restore the native VT login when the bcon service reaches its start limit. Keep normal stops and automatic retries separate.
- Return to the login terminal when rootless bcon loses both seat device access and DRM control after a logind restart. This ends the affected shells.
- Rebuild the OpenGL ES context and repaint panes after runtime EGL context loss on a usable display. Log pane and tab creation errors.
- Allow new service panes and tabs only from an identified non-root login. Holding a creation shortcut opens one pane or tab.
- Carry Caps Lock and Num Lock across service keyboard fallback. Count mouse buttons across devices and finish application drags on VT loss or resume.
- Keep a partially entered username at the service prompt until submission. Authentication timeouts still apply in login. SELinux installations keep the system login prompt.
- Restore kernel keyboard input on a verified service VT when libinput has no typing keyboard. Resume libinput after transient failures and keep held keys on other keyboards during hotplug.
- Use system XKB layout assignments when no layout was selected. Support dead keys and Compose outside IME and Kitty keyboard handling. Match input and DRM devices to the session seat.
- Restore static console output and clear held input after suspend, including when the active VT stays the same. Ignore delayed VT acquisition signals while another console is active.
- Keep the login service running when the last pane or tab is closed. Reset inherited job-control signals for PTY children and restore VT control on setup failure.
- Reflect local input on the user's foreground login VT so logind can distinguish typing from an idle rootless session.
- Synchronize keyboard lock LEDs across VT switches and device changes. Refresh the login banner and read trusted `issue` files and `issue.d` fragments under `/etc`, `/run` and `/usr/lib` on each service login.
- Supply pixel dimensions at PTY creation and notify applications that request focus events when moving between panes or tabs.
- Copy, select words and search across soft wraps without inserting padding before wide characters. Preserve blank lines, the scrollback view, retained selections and the current search hit across resize.
- Manually launched bcon can now restore the terminal and exit if the shell takes back the foreground during shutdown.
- Prevent the service and an alternate automatic login provider such as kmscon from accepting the same input on one VT. Release the service's private input method at logout.
- Register the primary service login on its VT and seat, including on Fedora and openSUSE with the RPM SELinux policy. Local power operations follow the system policy.
- Thin strokes are easier to see on light backgrounds. Dense bold CJK characters retain more space between strokes.

### Known limitations

- With mpv 0.40.0 on virgl, Kitty shared memory playback can drop frames. For direct transfer, run `mpv --vo=kitty --vo-kitty-use-shm=no video.mp4`.

## [1.9.1] - 2026-12-16

### Fixed

- Keep 1920×1080 on QEMU Standard VGA with 16 MiB of video memory when fragmented VRAM prevents a modeset or page flip. On `bochs-drm`, bcon briefly disables the display to retry the failed operation. The screen may go blank during recovery. See [#58](https://github.com/sanohiro/bcon/issues/58).

## [1.9.0] - 2026-12-15

bcon 1.9.0 lets you choose a resolution and rotation for each monitor. Kitty and Sixel images now stay with their text when you split a pane or change the font size.

### Display settings

- The default `auto` mode keeps a higher current resolution instead of switching to a lower preferred mode. For example, a KVM guest already running at 1920×1080 keeps that resolution even if the display prefers 1280×800. Thanks to [@iv4nconnect](https://github.com/iv4nconnect) for the detailed KVM report in [#58](https://github.com/sanohiro/bcon/issues/58).
- Run `bcon --list-modes` to see supported modes and monitor IDs. Set resolution and rotation per monitor ID or DRM connector, and use `display.primary` to choose the preferred screen.
- Hold `Ctrl+Alt+Shift+P` for two seconds to switch monitors. If prompted, press `F12` to confirm or `Esc` to go back. After 15 seconds without confirmation, bcon tries to restore the previous display. See the [display guide](https://github.com/sanohiro/bcon/blob/v1.9.0/docs/display-selection.md) or [日本語ガイド](https://github.com/sanohiro/bcon/blob/v1.9.0/docs/display-selection.ja.md).

### Upgrade note for Kitty graphics and SSH

Kitty file, temporary file and shared memory transfers are now enabled by default for regular users, including on the systemd login console. Applications on an SSH host can ask bcon to open local images and remove temporary transfer files or shared memory objects. The helper uses the signed-in user's permissions.

To restrict these transfers, set `allow_kitty_remote = false` under `[security]`. Existing explicit settings still apply. See [image permissions](https://github.com/sanohiro/bcon/blob/v1.9.0/docs/permissions.md) or [日本語ガイド](https://github.com/sanohiro/bcon/blob/v1.9.0/docs/permissions.ja.md).

### Fixed

- Preserve inline images after the displaying program exits. Keep following text clear of images when shrinking the font, wrap images at the right margin and retain visible portions when scrollback fills up.
- Keep the cursor and wide characters aligned when text wraps, and release memory held by interrupted image transfers and expired history.
- Clean up foreground jobs when a pane closes and keep virtual console shortcuts responsive when the input method stalls.
- Allow the RPM login service to verify foreground process groups for Japanese input under SELinux. Limit image file opens and cleanup to the unprivileged session helper.
- Keep temporary images and shared objects when PNG, JPEG or compressed pixel decoding fails. Display decoded images even if the sender already removed the temporary file.
- Keep other panes responsive while reading image files and preserve the last working configuration when a reload fails.
- Restore screenshot saving and support image file symlinks on SELinux systems using the RPM login service.

### Known issue

- [#19](https://github.com/sanohiro/bcon/issues/19) remains open. A user reported a system hang after several minutes in rootless mode. The cause and whether it affects 1.9.0 are unconfirmed.

## [1.8.0] - 2026-12-14

bcon 1.8.0 adds signed RPMs for Fedora and openSUSE, improves scrolling and input response, and fixes image sizing and Japanese text composition at the edge of the screen.

For a minimal system or Japanese input, see the [installation guide](https://github.com/sanohiro/bcon/blob/v1.8.0/docs/installation.md) or the [Japanese guide](https://github.com/sanohiro/bcon/blob/v1.8.0/docs/installation.ja.md).

### Known issue

- [Issue #19](https://github.com/sanohiro/bcon/issues/19) remains open. A user reported a system hang after several minutes in rootless mode. The cause and whether it affects this version are unconfirmed.

### Added

- Render COLRv1 emoji, including flags and ZWJ sequences, with the existing glyph atlas.
- Build signed x86_64 and aarch64 RPMs and publish DNF and Zypper metadata alongside APT.
- Include a dedicated SELinux policy for the systemd login console and its user IME in Fedora and openSUSE RPMs.
- Test RPM upgrades, service login, logout, reauthentication, Japanese input, Nerd Font icons and graphics with SELinux enforcing.
- Test the external Arch Linux AUR package and the current build in separate QEMU guests.
- The systemd login console supports Kitty shared memory after a non-root login when `security.allow_kitty_remote` is enabled. The session helper opens and removes objects as the logged-in user.
- Log startup stages with `BCON_STARTUP_TIMING=1` and frame completions with `BCON_FRAME_TIMING=1`.
- Bind `previous_prompt` and `next_prompt` to navigate OSC 133 shell prompts in scrollback.
- QEMU comparisons include foot, Alacritty and optional Rio on Weston.
- Headless QEMU tests drive applications, compare screenshots, measure visible latency and check video counters and stereo HDA output. GPU capture via virgl and a separate mpv test patch are optional.
- `scripts/bdir` buffers directory listings and requests synchronized display updates on a terminal.
- Kitty graphics: indexed-color images (`f=8`, `f=16`). They are drawn with the terminal palette and follow palette changes (OSC 4/10/11/12).
- Kitty graphics: feature queries (`a=q,e=<action>`) report the keys bcon supports.
- Kitty graphics: partial reads of files and shared memory with the `S` (size) and `O` (offset) keys.
- Sixel: the background mode (`P2`), the pixel aspect ratio and size from raster attributes, 1024 color registers, DECSDM (`?80`), cursor-right placement (`?8452`) and XTSMGRAPHICS queries.
- New control sequences: CHT, CBT, HPA, HPR, VPR, DECALN, LNM, DECSED/DECSEL, DECXCPR (`CSI ? 6 n`), XTWINOPS 19 and the 22/23 title stack, `?12` cursor blink, `?47`, and the URXVT mouse encoding (`?1015`). DECRQSS reports the current SGR.
- OSC colors accept `rgb:` with 1-4 hex digits per component, `#RRRGGGBBB`, `#RRRRGGGGBBBB` and `rgbi:`. OSC 10/11/12 take chained values (`OSC 10;fg;bg;cursor`).
- Automatically request early loading of Mozc when the active fcitx5 group includes it. This keeps the selected input method unchanged.
- `BCON_LATENCY=1` logs key-to-screen latency per stage (input queue, PTY write, echo, render, swap, page flip), including the IME preedit round trip, individual fcitx5 request times and a frame timing summary every 5 seconds.

### Changed

- Debian and Ubuntu packages now depend on Mesa DRI drivers and the fontconfig tools.
- Read only the requested Kitty file or shared memory range. Check file type, size and raw pixel dimensions before decoding. Only accept shared objects owned by the session user.
- Read packed RGB from shared memory in 192 KiB blocks before uploading RGBA textures.
- Read Kitty shared memory before unlinking and closing it. Check the object identity before cleanup to avoid deleting a replacement frame.
- Decode complete 4096-byte Kitty continuation payloads directly from the PTY input buffer.
- Keep blank rows compact when creating or resizing screens. Skip glyph work for empty rows and trailing spaces in plain text.
- Reuse an equally sized pixel buffer for chunked Kitty RGB images and avoid clearing pixels that the decoder overwrites.
- Draw single-pane image updates directly into the back buffer to skip a full-screen copy during Kitty and Sixel playback.
- Reuse the DRM framebuffer registration for each GBM scanout buffer until that buffer is destroyed.
- Limit scrollback row storage growth and release large history buffers when the application clears saved lines (ED 3).
- Skip redundant redraws when fcitx5 clears an already empty candidate list or preedit. This lets bcon read the application's response sooner.
- Wait for newly launched fcitx5 to register on D-Bus during background setup. Read only the start of the foreground process status for IME permission checks.
- Read up to 24 KiB of queued PTY text while retaining 4 KiB parser checks for input responsiveness. Keep the same display deadline across short reads during a scroll burst. Drain queued output between rendering stages and use a temporary reader for repeated short writes during single-pane scrolling. This helps commands like ls finish sooner.
- Reuse rendered rows for small scrolls when a second framebuffer costs at most 8 MiB.
- Accelerate common SGR sequences and long Japanese runs on SSSE3 CPUs. Search compact history and resize fitting lines without expanding them.
- Process mixed runs of wide characters, emoji and ASCII within a single compact row.
- Use circular storage for screen rows and soft-wrap flags during full-screen scrolling.
- Update character widths and emoji data to Unicode 18.0. Symbols such as ☰ now occupy two columns.
- Move compact text rows into scrollback, parse common ASCII and Japanese text in runs and batch scrolling while polling for input.
- Overlap GBM, font and input setup. On an active display, regular user shells can start once the grid size is known. Privileged login still waits for display and input initialization.
- Load color emoji on demand and grow LCD and emoji textures as glyphs fill the atlas.
- Decode chunked Kitty RGB as it arrives, reuse storage for shared memory frames and stage large replacements during pending display flips. Use SIMD for Base64 and supported RGB conversions.
- Reuse storage while growing Sixel images and expand palette indices directly into the output buffer.
- Faster rendering and input: scrolling rotates rows instead of moving the cell buffer; mouse motion is reported only when the cell changes; selection drags, focus changes and off-screen image animations redraw only what changed; shaped rows are kept across cache resets.
- Typed characters are drawn in the same frame as their echo instead of one frame later (bcon waits up to 4 ms for the echo).
- After a page-flip timeout, bcon uses synchronous modesets for 5 seconds and then resumes page flips, instead of staying on the slower modesets for the rest of the session. Only three consecutive timeouts disable page flips.

### Fixed

- Resolve the desktop session binary next to the launcher on both `/usr/bin` and `/usr/local/bin` installations.
- Show the distribution name and align lines in Fedora and Arch Linux console login banners.
- Draw color emoji in inline IME preedit and candidate lists using the same grapheme atlas as committed text.
- Align glyphs to whole pixels so text stays in place when switching between the grid and IME preedit on rotated displays.
- Keep inline IME composition and the caret within the active pane near its right edge.
- Redraw the affected row when a combining mark or emoji sequence arrives across frame boundaries.
- Erase LCD glyph fringes in the left and right margins when redrawing rows in a single pane.
- Handle mpv Kitty shared memory frames with `m=1` when remote transfers are enabled.
- Images: a new Sixel or Kitty image is drawn right away even when nothing is printed after it (yazi's Sixel preview stayed invisible).
- Images: rows uncovered when an image is dropped by a region scroll, a re-transmit or `ED 3` are redrawn. Images sent without `i=`/`I=` are freed once their last placement is gone.
- The pending wrap at the last column is cancelled before cursor movement, LF, RI, BS, EL, ECH, DCH and ICH. ICH and DCH no longer split wide characters. ED 3 clears only the scrollback. CHA keeps the row in origin mode; CUU/CUD stop at the scroll margins. Sixel HLS colors use DEC's hue wheel.
- Panes: navigation prefers side neighbors over diagonal ones, the remaining panes are resized when the last tab closes its pane, and the `ctrl++` keybind parses.
- Kitty graphics: images on the main screen come back after an alternate-screen app such as vim or less exits.
- Kitty graphics: `a=p` replies `OK` or `ENOENT`, and replies include the `I` and `p` keys. Image numbers (`I=`) now refer to the newest image with that number for put, delete, frame and animation commands. Sending both `i` and `I` is rejected with `EINVAL`.
- Kitty graphics: a placement with the same image id and placement id replaces the previous one.
- Kitty graphics: `clear` (`ESC[2J`) also removes images placed with `C=1`, as in kitty. Images in the scrollback stay.
- Kitty graphics and Sixel: images without `c`/`r` are drawn at their pixel size instead of being stretched to whole cells. With only `c` or only `r`, the other dimension follows the aspect ratio.
- Kitty graphics: a z-index below -1,073,741,824 draws under cells with a non-default background. Other negative z-index images are no longer covered by cell backgrounds.
- Kitty graphics animation: loading mode (`s=2`) plays and waits for new frames. Gapless frames (negative `z`) are skipped. Setting the state restarts the loop count, so a finished animation can be replayed. A frame keeps its gap when it is edited, or when `a=a` omits `z`.
- Kitty graphics: a delete sent during a chunked transfer aborts the transfer. Put and animation commands no longer corrupt a transfer in progress.
- Kitty graphics: `a=T` honors the `X`/`Y` cell offsets and relative placement. Relative placements use the `w`/`h` source rectangle.
- Kitty graphics: an unknown `f` format is rejected instead of being read as RGBA.
- Kitty graphics: Unicode placeholders use kitty's full diacritic table (the old one diverged after index 33), inherit omitted row/column/id parts from the cell to the left, and keep the image's aspect ratio.
- Kitty graphics: relative placements follow their parent when it moves and are removed with it; cycles and chains deeper than 16 are rejected.
- Kitty graphics: file and shared-memory errors all reply `EBADF` without revealing whether a path exists. Over quota, images without placements are evicted first.
- Sixel: images are as large as their painted pixels and declared raster size; trailing empty rows and columns no longer cost an extra cell row. Color registers above 255 no longer fall back to register 0.
- OSC replies end with the same terminator (BEL or ST) as the request. Titles, OSC 8 links, OSC 7 paths and OSC 99 payloads may contain `;`. OSC 1 no longer replaces the window title. OSC 104 resets every listed color.
- OSC 99 notifications: `e=1` payloads are decoded as base64 instead of closing the notification, `p=close` closes, and chunks are concatenated.
- OSC 9;4 progress without a percent (indeterminate) no longer clears the bar.
- Emoji: text-default pictographs such as 🖥 (U+1F5A5) take one cell, as wcwidth expects. ZWJ sequences with text-default parts (👨‍⚕️, 🏳️‍⚧️) stay one cluster. A lone skin tone modifier is shown instead of dropped. VS16 widens emoji only.
- Emoji fit into one cell when they could not be widened, and screens with more than 1024 emoji draw them all. The block cursor covers both cells of a wide character.
- Kitty keyboard protocol: the main and alternate screens keep separate flag stacks.
- DECSTBM with an invalid region no longer moves the cursor. Unsupported character set designators select ASCII. Out-of-range SGR colors are ignored. Tab stops survive a resize. IL and DL move the cursor to the left margin.
- DA1 no longer claims 132-column mode or the DEC locator.

## [1.7.1] - 2026-12-08

### Fixed

- Apps such as casty can use Kitty file transfer with the default settings, including in the systemd login console. A persistent helper opens private staged files as the logged-in user. Kitty image queries now report whether the terminal can actually load the supplied image.
- Ctrl+V works in apps that request a paste through OSC 52. Other applications keep their own Ctrl+V key bindings. Clipboard queries without a paste key still require explicit permission.

## [1.7.0] - 2026-12-08

### Changed

- bcon now processes keyboard, mouse and terminal input while waiting for the display to present a frame. Under continuous text output on the 60 Hz Ubuntu test VM, median time from a mouse request to delivery at the PTY fell from 16.72 ms to 5.09 ms. [Benchmark details](https://github.com/sanohiro/bcon/pull/35)

### Security

- IME and clipboard access are scoped to the login session. A fresh login starts with an empty clipboard.
- Apps can still copy via OSC 52, and bcon’s paste shortcut still works. Apps that read the clipboard via OSC 52 now need `security.allow_clipboard_read = true`.
- Kitty image transfers now default to direct mode. If a preview stops displaying images, select `direct` in the preview tool. Root services accept only direct transfers. [Clipboard and image permissions](https://github.com/sanohiro/bcon/blob/v1.7.0/docs/configuration.md#clipboard-and-image-permissions)

### Fixed

- Terminal apps with mouse tracking can now receive side-button clicks and horizontal scrolling from wheels and touchpads. [#34](https://github.com/sanohiro/bcon/issues/34)
- Reading scrollback or selecting text in history now keeps the same lines on screen as output arrives. Typing or pasting returns to live output.
- Kitty clients can transmit an image and define a Unicode placeholder placement in one command (`a=T,U=1`). Screen clears, text writes and scrolling preserve virtual placement definitions.
- Synthetic italic and bold italic text use grayscale antialiasing and a centered slant to reduce colored fringes and ink spilling into adjacent cells.

### Acknowledgments

Thank you to Yuan Xin (@QinThirteen) for three changes we adapted from the ncon fork. The original commits cover [scrollback anchoring](https://github.com/nefinita/ncon/commit/0ce251a8588b6a59ff1464f093df9698da97f78e), [Kitty virtual placement lifetime](https://github.com/nefinita/ncon/commit/b2c00e1d09f250b37a8fd2118da6fe661ddfdc5c), and [synthetic italic rendering](https://github.com/nefinita/ncon/commit/c04671ef55644c1face85cfb529c1262a2879dac). Yuan also [reported the combined Kitty transmit-and-place issue](https://github.com/nefinita/ncon/issues/2).

## [1.6.1] - 2026-12-06

### Fixed

- The VT service waits for its console to become active and can be stopped while waiting. Leaving another console in the foreground no longer causes repeated service restarts. [#29](https://github.com/sanohiro/bcon/issues/29)
- When bcon runs as root, split panes and new tabs now give the logged-in user ownership of their pseudo-terminal, so the same user can write to it from another session. [#26](https://github.com/sanohiro/bcon/issues/26)
- Closing a pane now closes its PTY master file descriptor exactly once.

## [1.6.0] - 2026-12-06

### Added
- Text selection keys (`select_left`, `select_right`, `select_up`, `select_down`, `select_home`, `select_end`) are configurable. An empty array passes the key to the application ([#30](https://github.com/sanohiro/bcon/pull/30)).
- Keybinds accept `[`, `]` and `\` (`bracketleft`, `bracketright`, `backslash`).
- `Shift+drag` selects text and `Shift+Middle click` pastes while an application has mouse reporting enabled, as in xterm and kitty.

### Changed
- `Shift+Arrow` and `Shift+Home/End` reach full-screen applications on the alternate screen (Neovim, Emacs, less) instead of starting a bcon selection. Selection keys now require their exact modifiers, so `Alt+Shift+Arrow` reaches the application instead of extending the selection. tmux, screen and zellij also use the alternate screen, so at a shell inside them `Shift+Arrow` goes to the multiplexer; use its copy mode or bcon's copy mode instead.

### Fixed
- Keybinds and key encoding honor XKB modifier remaps such as `ctrl:swap_lalt_lctl`; key repeats pick up modifier changes made while the key is held ([#30](https://github.com/sanohiro/bcon/pull/30)).
- A text selection survives pressing a modifier alone, so typing the copy chord starting with `Ctrl` no longer clears it before it is copied.
- A mouse selection is no longer dropped mid-drag when a full-screen application redraws the screen.
- Kitty keyboard protocol: `Ctrl+letter` and `Ctrl+punctuation` (Latin layouts) are encoded as CSI u in disambiguate mode instead of legacy control bytes ([#30](https://github.com/sanohiro/bcon/pull/30)).

## [1.5.1] - 2026-09-28

### Fixed
- Release binaries now run on Ubuntu 22.04, Debian 12 (bookworm) and 64-bit Raspberry Pi OS. Builds produced on Ubuntu 24.04 require `GLIBC_2.39`; a second set built on Ubuntu 22.04 needs only glibc 2.34 and is published as the apt `legacy` suite, which `install.sh` selects from the system's glibc version ([#22](https://github.com/sanohiro/bcon/issues/22)).
- Declare the `libc6` version each `.deb` actually needs, derived from the binary's symbol versions. Previously apt installed a package the system could not run and the failure only appeared at startup.
- Build packages with `dpkg-deb --root-owner-group`. Installed files carried the CI runner's uid instead of `root`.
- `install.sh` can be run again on a machine that already has the keyring: `gpg --dearmor` no longer stops at an overwrite prompt, which has no tty under `curl | sh`.
- Add `libsystemd-dev` to the build dependencies. `libseat.pc` requires it, so building from a clean checkout following `docs/installation.md` failed at `libseat-sys`.
- Restore the executable bit on `tests/automation/bcon-test-input`.

## [1.5.0] - 2026-09-26

### Added
- Clockwise display rotation (`0`, `90`, `180`, `270`) for tablets and portrait monitors, including rendering, pointer coordinates, and framebuffer updates ([#17](https://github.com/sanohiro/bcon/issues/17)).
- Interactive rendering and rotated-pointer checks, plus bounded rendering and virtual-keyboard stress tools in `tests/`.
- Shared agent instructions and task handoff documentation.

### Fixed
- NumLock-off keypad navigation now works like dedicated arrow, Home, End, PageUp, PageDown, Insert, and Delete keys ([#18](https://github.com/sanohiro/bcon/issues/18)).
- Kitty image transfers finish when the last chunk omits `m`.
- Config watching ignores sibling files, coalesces pending events, and supports relative config paths and atomic saves.
- Honor `font.render_mode = "grayscale"` when initializing the glyph atlas.

## [1.3.1] - 2026-04-04

### Added
- SGR-Pixels mouse mode (DECSET 1016) — reports mouse coordinates in pixel units for sub-cell precision ([#4](https://github.com/sanohiro/bcon/pull/4), contributed by [@kay-ws](https://github.com/kay-ws))

## [1.3.0] - 2026-03-31

### Added
- Kitty Graphics animation: frame storage (a=f), playback engine with timer, animation control (a=a), frame composition (a=c)
- Kitty Graphics Unicode placeholder (U+10EEEE): virtual placements, diacritical row/col decoding, UV sub-region rendering
- Kitty Graphics relative placement (P, Q, H, V): position images relative to parent
- Kitty Graphics cell offset (X, Y): sub-cell pixel positioning
- Kitty Graphics source rect (w, h): display cropped region of image
- Kitty Graphics delete targets: d=r/R (ID range), d=f/F (animation frames)
- Kitty Graphics test suite expanded to 26 tests

### Fixed
- Z<0 images no longer flicker on mouse click (background skip for image areas)
- Z<0 images preserved from text overwrite
- Source rect parameters (w/h) now properly parsed and passed through all code paths

## [1.2.0] - 2026-03-29

### Added
- Kitty Graphics scroll tracking — images scroll with text, visible in scrollback
- Kitty Graphics Z-order — `z<0` draws below text, `z>=0` draws above text (2-pass rendering)
- Kitty Graphics delete targets: `d=z/Z` (by z-index), `d=q/Q` (by coordinate + z-index)
- Kitty Graphics test suite (21 tests covering display, deletion, scroll, z-order)
- Kitty Graphics Protocol implementation status doc (`docs/kitty-graphics-status.md`)

### Fixed
- Kitty Graphics image deletion (`a=d`) — default target, redraw trigger, all coordinate-based targets
- Kitty Graphics `z<0` images preserved from text overwrite (matches kitty spec)
- Kitty Graphics LRU cache: O(n) Vec replaced with O(1) generation counter

## [1.1.1] - 2026-03-29

### Fixed
- Kitty Graphics image deletion (`a=d`) now works — default target `d=a` was broken, screen wasn't redrawn after deletion
- Kitty Graphics texture cache LRU eviction replaced O(n) Vec with O(1) generation counter — fixes freeze with rapid image updates (e.g., Xkitty)

### Added
- Kitty Graphics delete targets: `d=a/A`, `d=i/I`, `d=n/N`, `d=c/C`, `d=p/P`, `d=x/X`, `d=y/Y` (uppercase frees image data, lowercase removes placements only)
- Kitty Graphics Protocol implementation status doc (`docs/kitty-graphics-status.md`)
- Kitty Graphics test suite (`tests/kitty-graphics-test.sh`)

## [1.1.0] - 2026-03-18

### Added
- Touchpad gesture support: 3-finger swipe for tab switching, pinch to zoom font size
- Touchpad settings: `tap_to_click`, `natural_scroll`, `disable_while_typing` in `[mouse]`
- `[mouse] speed` config option with resolution auto-scaling for HiDPI displays
- `[drm] device` config option (`"auto"` or explicit path like `"/dev/dri/card1"`)

### Fixed
- Hardware cursor hotspot offset — click position now matches crosshair center
- DRM auto-detect probes each GPU for connected displays (fixes Optimus laptops)
- Login screen idle timeout no longer triggers systemd restart loop
- Mouse speed: explicitly configured values used as-is, auto-scale only at default
- Emacs preset: close_pane keybind conflict resolved

## [1.0.4] - 2026-03-18

### Fixed
- Login screen idle timeout causing screen flicker — `login(1)` default 60s timeout triggered a systemd restart loop; now disabled via `LOGIN_TIMEOUT=0`

## [1.0.3] - 2026-03-18

### Fixed
- Hardware cursor hotspot offset — click position now matches crosshair center (was offset by cursor image size on some GPUs)
- Mouse speed auto-scaling: explicitly configured `speed` is used as-is; auto-scale only applies at default (1.0)

### Added
- `[mouse] speed` config option — cursor speed multiplier, auto-scaled by resolution when not set
- Font size documentation with resolution-based recommendations

## [1.0.2] - 2026-03-18

### Fixed
- DRM auto-detect now probes each GPU for connected displays instead of always using card0
  - Fixes Optimus laptops (Intel + NVIDIA) where card0 (NVIDIA) has no connected connectors

### Added
- `[drm] device` config option ("auto" default, or explicit path like "/dev/dri/card1")

## [1.0.1] - 2026-03-16

### Fixed
- Emacs preset: close_pane keybind (Ctrl+Shift+W) conflicted with copy — changed to Alt+Shift+W

## [1.0.0] - 2026-03-15

### Added
- Documentation site: `docs/` with installation, configuration, keybinds guides (EN/JA)
- CI workflow: `cargo build` on push/PR with Rust cache
- LICENSE file, social preview image
- Release badge and CI badge on README

### Changed
- README slimmed down (~150 lines), detailed docs moved to `docs/`
- OpenGL ES requirement corrected to 3.0+ (matches actual shader version)

## [0.6.1] - 2026-03-09

### Fixed
- Nerd Font auto-detection now scans `/usr/local/share/fonts/` (system-wide install path)
- README: Nerd Font install instructions now use `/usr/local/share/fonts/` for systemd compatibility

## [0.6.0] - 2026-03-08

### Added
- Font ligature support (FiraCode, JetBrains Mono, etc.)
- Split panes with binary tree layout (horizontal/vertical)
- Multiple tabs with tab bar
- Pane navigation, resize, zoom
- Mouse click to switch pane focus
- Dead pane auto-close

### Improved
- Input responsiveness

## [0.5.1] - 2026-03-01

### Fixed
- Allow Kitty graphics remote transfer (`t=f`/`t=t`/`t=s`) by default

## [0.5.0] - 2026-02-28

### Added
- Security hardening
- Performance improvements
- Code quality improvements

## [0.4.0] - 2026-02-24

### Added
- Notification system: OSC 9 (iTerm2) and OSC 99 (Kitty) protocols
- Toast overlay with progress bar
- Notification panel (Ctrl+Shift+N) and mute toggle (Ctrl+Shift+M)
- Control sequence improvements

## [0.3.0] - 2026-02-18

### Added
- Font name resolution via fontconfig
- Mouse protocol improvements (SGR-Pixels)
- Rendering quality improvements
- IME preedit display fix
- Headless IME auto-setup (fcitx5 via D-Bus)

## [0.2.17] - 2026-02-14

### Fixed
- GDM login session: keyboard initialization no longer requires TTY
- evdev keyboard via libseat now works standalone (no TTY needed)

## [0.2.16] - 2026-02-14

### Fixed
- Import AsFd trait for libseat Device fd access

## [0.2.15] - 2026-02-14

### Fixed
- libseat Device fd access: use as_fd().as_raw_fd()

## [0.2.14] - 2026-02-14

### Fixed
- Build errors with libseat 0.2 API changes
- Unused import warnings
- Unreachable pattern warning in emoji detection

## [0.2.13] - 2026-02-14

### Fixed
- CI build failure: add libseat-dev to build dependencies
- .deb package now includes libseat1 as runtime dependency
- .deb package now includes bcon.desktop and bcon-session

## [0.2.12] - 2026-02-14

### Changed
- Added explicit release instructions to CLAUDE.md

## [0.2.11] - 2026-02-14

### Changed
- libseat (seatd) now enabled by default
- Single binary works for both root and GDM/SDDM login sessions

### Added
- bcon-session wrapper script for login session support
- GDM/SDDM login session documentation

### Fixed
- bcon.desktop now correctly configured for xsessions

## [0.2.10] - 2026-02-14

### Added
- Programmatic Powerline triangle rendering (E0B0-E0B3)
- Smoothstep anti-aliasing for Powerline glyphs
- Powerline support documented in README

## [0.2.9] - 2026-02-13

### Fixed
- LCD subpixel rendering on colored backgrounds (yazi highlight text smearing)
- Box-drawing characters (─│┌┐└┘├┤┬┴┼) now pixel-perfect aligned
- Rounded corners (╭╮╯╰) properly connect with adjacent lines

### Added
- Per-instance LCD disable for grayscale AA on high-chroma backgrounds
- Anti-aliased programmatic rendering for box-drawing characters
- Terminal feature stubs: cursor style (DECSCUSR), focus events, OSC 7/10/11

## [0.1.0] - 2026-02-09

### Added

#### Rendering
- GPU-accelerated rendering via OpenGL ES (DRM/KMS + EGL + GBM)
- LCD subpixel rendering for crisp text
- Font ligature support (FiraCode, JetBrains Mono, etc.)
- Color emoji rendering (Noto Color Emoji)
- True Color (24-bit) support

#### Graphics Protocols
- Sixel graphics display
- Kitty graphics protocol (direct, file, shared memory, temp file transmission)

#### Terminal Emulation
- VT220/xterm compatible escape sequence handling
- Scrollback buffer (configurable, default 10,000 lines)
- Mouse support (X10, SGR, URXVT protocols)
- OSC 52 clipboard integration
- OSC 7 current directory tracking
- OSC 8 hyperlinks
- OSC 10/11 color queries
- Bracketed paste mode
- Synchronized output (CSI ? 2026)
- Focus events (CSI ? 1004)
- Cursor styles (Block, Underline, Bar)
- Kitty keyboard protocol

#### Input
- Full keyboard support via evdev + xkbcommon
- Japanese input via fcitx5 D-Bus integration
- Automatic IME disable for vim/emacs/etc.
- Configurable key repeat delay/rate

#### User Experience
- Vim-like copy mode for text selection
- Incremental search in scrollback
- Screenshot to PNG
- Runtime font size adjustment
- Visual bell (border flash)
- URL detection with Ctrl+Click
- TOML-based configuration
- Multiple keybind presets (default, vim, emacs, japanese)

#### Terminal Detection
- XTGETTCAP (DCS + q) support for capability queries
- Enhanced DA1/DA2 responses
- TIOCGWINSZ with pixel dimensions
- CSI 14/16/18 t window size queries

### Notes

- First public release
- Designed for Linux console (TTY) without X11/Wayland
- Requires root or logind session for DRM access
