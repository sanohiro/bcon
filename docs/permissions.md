# Advanced clipboard and image transfer settings

**English** | [Japanese](permissions.ja.md)

Most users can keep the defaults. To change them, add only the settings you need under `[security]` in your [configuration file](configuration.md#config-file-locations).

## Clipboard

Panes and tabs opened from the same login share a clipboard. A new login starts with an empty clipboard.

With `allow_clipboard_read = false` (the default), apps can still copy text and you can paste in casty with `Ctrl+V`. Setting it to `true` lets apps, including those on an SSH server, read your local clipboard without a paste action.

## Kitty image transfers

With `allow_kitty_remote = true` (the default), regular users can use direct transfers, files, temporary files and shared memory. Only direct transfers are available at the login prompt or when logged in as root.

When you connect over SSH from bcon, remote apps can ask bcon to read local files as images. bcon may remove temporary files or shared memory after transfer. These operations use the local login account’s permissions.

Setting `allow_kitty_remote = false` restricts transfers **both locally and over SSH** to direct transfers and files from your private temporary directories. See [limits by transfer method](kitty-graphics-status.md#transfer-modes).

## If shared memory does not work

- Over SSH, use [direct transfer](../README.md#video-playback-with-mpv). Your local bcon cannot access the remote machine’s shared memory.
- Locally, check for an old `allow_kitty_remote = false` setting. An unreadable or invalid configuration file at startup triggers the same restriction.
