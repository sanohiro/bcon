# Set up an Fcitx5 profile for bcon

First install the packages and enable `ime = true` under `[terminal]` as described in the [Chinese](chinese.md#input) or [Korean](korean.md#input) guide. Note the engine name you need.

| Input method | Engine name |
|---|---|
| Pinyin | `pinyin` |
| Chewing (Zhuyin) | `chewing` |
| Hangul | `hangul` |

Make profile changes **as the login user** while Fcitx5 is stopped. A running Fcitx5 instance can write its settings back when it exits. If you already use Fcitx5, [keep your existing profile](#existing-profile).

## New profile

Run this before starting Fcitx5 for the first time. Change the first line to `engine=chewing` or `engine=hangul` if needed. The example uses a US keyboard. For another layout, change both occurrences of `us`.

```sh
engine=pinyin
profile="$HOME/.config/fcitx5/profile"
mkdir -p "$HOME/.config/fcitx5"
if [ -e "$profile" ] || [ -L "$profile" ]; then
    echo "Keeping existing profile at $profile"
else
    cat >"$profile" <<PROFILE
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=$engine

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=$engine
Layout=

[GroupOrder]
0=Default
PROFILE
fi
```

For a single engine, skip to [starting bcon](#start-bcon).

## Existing profile

Back up `~/.config/fcitx5/profile` before editing. Keep your keyboard, current `DefaultIM` and existing items. Add each new engine once to the active group. For example, if group 0 already contains `keyboard-us` and `mozc` as items 0 and 1, insert this before `[GroupOrder]` to add Pinyin.

```ini
[Groups/0/Items/2]
Name=pinyin
Layout=
```

Use your group number and the next consecutive item number. Substitute `chewing` or `hangul` for `pinyin` as needed. If you want a different method to activate first, set `DefaultIM` in that group to its engine name.

### Switch between engines

Use your Fcitx5 shortcut to cycle through the group. For an optional console-friendly binding, edit `~/.config/fcitx5/config`. The following example assigns `Ctrl+.`. If the section already exists, add the binding with the next free number to preserve your shortcuts.

```ini
[Hotkey/EnumerateForwardKeys]
0=Control+period
```

With Mozc, Pinyin, Chewing and Hangul in that order, we activated Mozc with `Ctrl+Space`, then pressed `Ctrl+.` once per switch to try the other three. Finish composing before switching. These profile and shortcut settings also affect other Fcitx5 sessions for the same user.

## Start bcon

- **Running bcon yourself** — Start `bcon` from a local Linux console as a regular user. To try a separate session bus, use `dbus-run-session -- bcon`.
- **Bundled systemd service** — Use `/etc/bcon/config.toml` for bcon settings. The service starts a private bus and Fcitx5 for the user after login. The profile still belongs in that user's home directory. Apply changes on the next service start after saving your work.

Try the [Chinese](chinese.md#try-it) or [Korean](korean.md#try-it) examples. By default, `Ctrl+Space` switches between the keyboard and the selected engine. The [bcon IME shortcut](keybinds.md) toggles the entire integration.

If you only get Latin letters, check that the engine is in the active group and that you edited the [correct bcon config](configuration.md#config-file-locations). Test in `cat` after signing in as a regular user. The login prompt, standard password prompts with echo disabled and programs running as another user bypass the IME.
