# Escape sequences

English | **[Japanese](escape-sequences.ja.md)** · [README](../README.md)

This page lists the control sequences bcon acts on. Anything not listed
is ignored. Kitty graphics has its own pages: see
[compatibility](kitty-compatibility.md) and [protocol status](kitty-graphics-status.md).

Applications such as shells, editors and file managers send these
sequences to move the cursor, set colors, switch modes and ask the
terminal about its state. Most users never type them. Use this page to
check whether a feature an application relies on is available.

## Notation

- `ESC` is byte `0x1B`. `CSI` is `ESC [`, `OSC` is `ESC ]`, `DCS` is
  `ESC P`, `APC` is `ESC _` and `ST` is `ESC \`.
- `Ps` is one number and `Pm` is a list of numbers separated by `;`.
  `…` stands for the parameters the sequence defines.
- OSC commands end with either `BEL` or `ST`. Replies use the terminator
  of the request.
- Names such as CUP or DECSET are the DEC and xterm mnemonics. Sequences
  without a standard name leave that column empty.

## Control characters

Single bytes that act immediately.

| Byte | Name | Effect |
|---|---|---|
| `0x07` | BEL | Bell |
| `0x08` | BS | Backspace |
| `0x09` | HT | Horizontal tab |
| `0x0A`–`0x0C` | LF, VT, FF | Line feed |
| `0x0D` | CR | Carriage return |
| `0x0E`, `0x0F` | SO, SI | Select the G1 or G0 character set |

## ESC sequences

Two- and three-byte sequences from the VT100 family.

| Sequence | Name | Effect |
|---|---|---|
| `ESC 7`, `ESC 8` | DECSC, DECRC | Save and restore the cursor |
| `ESC D` | IND | Move down one line, scrolling if needed |
| `ESC E` | NEL | Move to the start of the next line |
| `ESC M` | RI | Move up one line, scrolling if needed |
| `ESC H` | HTS | Set a tab stop |
| `ESC c` | RIS | Full reset |
| `ESC 6`, `ESC 9` | DECBI, DECFI | Index left or right |
| `ESC =`, `ESC >` | DECKPAM, DECKPNM | Application and numeric keypad |
| `ESC # 8` | DECALN | Fill the screen with `E` |
| `ESC ( B`, `ESC ) B` | SCS | ASCII in G0 or G1 |
| `ESC ( 0`, `ESC ) 0` | SCS | DEC Special Graphics in G0 or G1. Other sets fall back to ASCII. |

## CSI sequences

Most screen control goes through CSI. Omitted numbers default to 1 for
movement and editing, and to 0 elsewhere.

### Cursor and tabs

| Sequence | Name | Effect |
|---|---|---|
| `CSI Ps A`, `B`, `C`, `D` | CUU, CUD, CUF, CUB | Move up, down, forward, backward |
| `CSI Ps k`, `CSI Ps j` | VPB, HPB | Move up or backward |
| `CSI Ps a`, `CSI Ps e` | HPR, VPR | Move forward or down |
| `CSI Ps E`, `CSI Ps F` | CNL, CPL | Next or previous line |
| `CSI Ps G`, `` CSI Ps ` `` | CHA, HPA | Column absolute |
| `CSI Ps d` | VPA | Row absolute |
| `CSI Ps ; Ps H`, `f` | CUP, HVP | Cursor position |
| `CSI Ps I`, `CSI Ps Z` | CHT, CBT | Forward and backward tabulation |
| `CSI Ps g` | TBC | Clear tab stops |
| `CSI Ps W` | CTC | Set or clear horizontal tab stops (0, 2, 4, 5) |
| `CSI ? 5 W` | DECST8C | Reset tab stops to every eight columns |
| `CSI s`, `CSI u` | SCOSC, SCORC | Save and restore the cursor |
| `CSI Ps SP q` | DECSCUSR | Cursor style: block, underline or bar, blinking or steady |

### Erasing and editing

| Sequence | Name | Effect |
|---|---|---|
| `CSI Ps J`, `CSI Ps K` | ED, EL | Erase in display or line |
| `CSI ? Ps J`, `CSI ? Ps K` | DECSED, DECSEL | Erase only unprotected characters |
| `CSI Ps " q` | DECSCA | Protect or unprotect characters |
| `CSI Ps @`, `CSI Ps P` | ICH, DCH | Insert or delete characters |
| `CSI Ps X` | ECH | Erase characters |
| `CSI Ps L`, `CSI Ps M` | IL, DL | Insert or delete lines |
| `CSI Ps b` | REP | Repeat the preceding character |
| `CSI Ps SP @`, `CSI Ps SP A` | SL, SR | Shift text left or right |
| `CSI Ps ' }`, `CSI Ps ' ~` | DECIC, DECDC | Insert or delete columns |

### Scrolling and margins

| Sequence | Name | Effect |
|---|---|---|
| `CSI Ps S` | SU | Scroll up |
| `CSI Ps T`, `CSI Ps ^` | SD | Scroll down |
| `CSI Ps ; Ps r` | DECSTBM | Top and bottom margins |

Left and right margins (DECSLRM) are not supported.

### Rectangular areas

These act on a block of cells given as top, left, bottom and right.

| Sequence | Name | Effect |
|---|---|---|
| `CSI … $ v` | DECCRA | Copy a rectangle |
| `CSI … $ x` | DECFRA | Fill a rectangle |
| `CSI … $ z` | DECERA | Erase a rectangle |
| `CSI … $ {` | DECSERA | Erase unprotected characters in a rectangle |
| `CSI … $ r`, `CSI … $ t` | DECCARA, DECRARA | Change or reverse bold, underline, blink and inverse |
| `CSI Ps * x` | DECSACE | Attribute change extent |
| `CSI … # \|` | XTREPORTSGR | Report the attributes common to a rectangle |

### Text attributes

`CSI Pm m` (SGR) supports:

| Parameter | Effect |
|---|---|
| `0` | Reset |
| `1`, `2`, `3` | Bold, dim, italic |
| `4`, `4:0`–`4:5` | Underline: none, single, double, curly, dotted, dashed |
| `5`, `7`, `8`, `9` | Blink, inverse, hidden, strikethrough |
| `21` | Bold off |
| `22`–`25`, `27`–`29` | Turn the matching attribute off |
| `30`–`37`, `40`–`47`, `90`–`97`, `100`–`107` | 16 colors |
| `38;5;n`, `48;5;n` | 256 colors |
| `38;2;r;g;b`, `48;2;r;g;b` | True color. Colon forms are accepted. |
| `39`, `49` | Default foreground and background |
| `53`, `55` | Overline on and off |
| `58`, `59` | Underline color and reset |

| Sequence | Name | Effect |
|---|---|---|
| `CSI Pm # {`, `CSI Pm # p` | XTPUSHSGR | Save text attributes |
| `CSI # }`, `CSI # q` | XTPOPSGR | Restore text attributes |
| `CSI # P`, `CSI # Q`, `CSI # R` | XTPUSHCOLORS, XTPOPCOLORS, XTREPORTCOLORS | Palette stack |
| `CSI 1 ; n }`, `CSI 2 ; n }`, `CSI 3 ; n ; r ; g ; b }` | FbTerm | Indexed foreground, background and palette entry |

### Modes

| Sequence | Name | Effect |
|---|---|---|
| `CSI Pm h`, `CSI Pm l` | SM, RM | Insert mode (4) and line feed/new line mode (20) |
| `CSI ? Pm h`, `CSI ? Pm l` | DECSET, DECRST | [Private modes](#private-modes) |
| `CSI ? Pm s`, `CSI ? Pm r` | XTSAVE, XTRESTORE | Save and restore private modes |
| `CSI ? Pm t` | rxvt | Toggle private modes |
| `CSI Ps $ p`, `CSI ? Ps $ p` | DECRQM | Report a mode |
| `CSI ! p` | DECSTR | Soft reset |

### Reports

The application sends the request and reads the reply as input.

| Sequence | Name | Reply |
|---|---|---|
| `CSI c` | DA1 | `CSI ? 62 ; 4 ; 22 c` |
| `CSI > c` | DA2 | `CSI > 1 ; 100 ; 0 c` |
| `CSI = c` | DA3 | Unit ID |
| `CSI > q` | XTVERSION | `bcon` and its version |
| `CSI 5 n`, `CSI 6 n` | DSR, CPR | Status and cursor position |
| `CSI ? 6 n` | DECXCPR | Cursor position with page |
| `CSI ? Ps n` | DSR | Printer (15), keys (25, 26), locator (55, 56), macros (62, 63), data integrity (75), sessions (85) |
| `CSI ? 996 n` | | Light or dark color scheme |
| `CSI ? 998 n` | | Visibility |
| `CSI Ps x` | DECREQTPARM | Terminal parameters |
| `CSI 1 $ w`, `CSI 2 $ w` | DECRQPSR | Cursor information and tab stops |
| `CSI " v` | DECRQDE | Displayed extent |
| `CSI 1 $ u` | DECRQTSR | Terminal state (empty) |
| `CSI ? Pi ; Pa ; Pv S` | XTSMGRAPHICS | Sixel color registers and geometry |
| `CSI 14 t`, `16 t`, `18 t`, `19 t` | XTWINOPS | Size in pixels, cell size, size in cells, screen size |
| `CSI 22 t`, `CSI 23 t` | XTWINOPS | Push and pop the title |
| `CSI # S` | | Title stack depth |

### Keyboard

Applications use these to receive modified keys that legacy encodings
cannot express.

| Sequence | Name | Effect |
|---|---|---|
| `CSI > 4 ; Ps m` | XTMODKEYS | modifyOtherKeys level 0 to 2 |
| `CSI > m`, `CSI > 4 n` | | Reset or disable modifyOtherKeys |
| `CSI ? 4 m` | XTQMODKEYS | Report the modifyOtherKeys level |
| `CSI > Ps u`, `CSI < Ps u` | Kitty keyboard | Push and pop flags |
| `CSI = Ps ; Ps u` | Kitty keyboard | Set flags |
| `CSI ? u` | Kitty keyboard | Report flags |

[Keyboard reports to applications](configuration.md#keyboard-reports-to-applications)
describes the resulting key encodings.

## Private modes

Set with `CSI ? Pm h` and reset with `CSI ? Pm l`. `CSI ? Ps $ p`
reports whether a mode is set.

| Mode | Name | Effect |
|---|---|---|
| 1 | DECCKM | Application cursor keys |
| 5 | DECSCNM | Reverse video |
| 6 | DECOM | Origin mode |
| 7 | DECAWM | Auto-wrap |
| 8 | DECARM | Key repeat |
| 9 | | X10 mouse tracking |
| 12 | | Cursor blink |
| 25 | DECTCEM | Show the cursor |
| 45 | | Reverse wrap |
| 47, 1047 | | Alternate screen |
| 66 | DECNKM | Application keypad |
| 67 | DECBKM | Backspace sends BS |
| 80 | DECSDM | Sixel display mode |
| 1000, 1002, 1003 | | Mouse tracking: buttons, drag, any motion |
| 1004 | | Focus events |
| 1005, 1006, 1015, 1016 | | Mouse coordinates: UTF-8, SGR, urxvt, SGR pixels |
| 1007 | | Send the wheel as arrow keys on the alternate screen |
| 1010, 1011 | | Scrolling to the bottom on output or on key press (rxvt) |
| 1037 | | Delete sends DEL |
| 1048 | | Save and restore the cursor |
| 1049 | | Alternate screen with saved cursor |
| 1070 | | Give each Sixel image its own color registers |
| 2004 | | Bracketed paste |
| 2026 | | Synchronized output |
| 2031 | | Color scheme change notifications |
| 2033 | | Visibility notifications |
| 2048 | | In-band resize notifications |
| 8452 | | Leave the cursor to the right of a Sixel image |

## OSC sequences

Written as `OSC command ; data` followed by `BEL` or `ST`. They carry
text such as titles, colors, links and notifications.

| Command | Effect |
|---|---|
| `0`, `1`, `2` | Title |
| `4`, `104` | Set, query and reset palette colors |
| `7` | Working directory (file URL or kitty-shell-cwd URL) |
| `8` | Hyperlinks |
| `9` | Notification (iTerm2). `9;4` sets progress and `9;9` reports the working directory (ConEmu). |
| `10`, `11`, `12` | Set and query foreground, background and cursor colors |
| `39`, `49` | Aliases for foreground and background |
| `110`, `111`, `112` | Reset foreground, background and cursor colors |
| `17`, `19`, `117`, `119` | Set, query and reset selection background and foreground |
| `21` | Kitty color control |
| `22` | Pointer shape |
| `52` | Clipboard. See [permissions](permissions.md). |
| `66` | Kitty text sizing (width only) |
| `99` | Notification (Kitty) |
| `133` | Shell integration marks A, B, C, D and L |
| `666` | VTE progress |
| `776` | Report the cell size and baseline |
| `777` | Notification (rxvt `notify`) |
| `1337` | `SetMark` and `CurrentDir` (iTerm2) |
| `30001`, `30101` | Push and pop colors (Kitty) |
| `OSC P nrrggbb`, `OSC R` | Set and reset the palette (Linux console) |

## DCS and APC sequences

Control strings that carry larger payloads, such as images.

| Sequence | Name | Effect |
|---|---|---|
| `DCS … q` | Sixel | Display an image |
| `DCS + q … ST` | XTGETTCAP | Report terminfo capabilities |
| `DCS $ q … ST` | DECRQSS | Report SGR, margins, cursor style, protection, modifyOtherKeys, attribute extent and screen height |
| `APC G … ST` | Kitty graphics | See [protocol status](kitty-graphics-status.md) |
