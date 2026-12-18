# Display settings

**English** | [Japanese](display-selection.ja.md)

No setup is required. bcon selects **one monitor** on the chosen GPU, then sets the resolution and rotation for that screen.

## Monitor priority at startup

1. Set `primary` to a monitor ID or connector name to give that screen first priority.
2. If you omit `primary` or the monitor is unavailable, bcon prefers external monitors. For common connectors, the order is HDMI → DisplayPort → DVI → VGA → built-in display.
3. Ties go to the first monitor in the list. With `prefer_external = false`, only `primary` takes precedence over list order.

## Per-monitor settings

Run `bcon --list-modes` to check supported modes. Copy the `[display.outputs."…"]` line for the screen you want to configure.

- **Monitor ID** is recommended. The settings follow the monitor to another port if it reports the same ID.
- **Connector name** (such as `HDMI-A-1`) works when an ID is missing or duplicated. The settings apply to any monitor connected to that port.
- **Common settings** go in `[display]`. This is all you need if you want the same settings on every monitor.

This example rotates one external monitor and explicitly selects `auto` for the others. Replace both occurrences of the example ID with the ID from your list.

```toml
[display]
resolution = "auto"
rotation = 0
primary = "edid-v1-3c9db20b0746531c"  # Optional. Give this screen priority.

[display.outputs."edid-v1-3c9db20b0746531c"]
resolution = "2560x1440@60"
rotation = 90
```

For each setting, bcon checks the **monitor ID → connector name → common settings** in order. If you set only `rotation` for a monitor, its resolution comes from the connector or common settings.

If your [configuration file](configuration.md#config-file-locations) already has a `[display]` section, edit it in place. [Restart bcon](configuration.md#display-settings) to apply the changes.

## Resolution and rotation

If no `resolution` applies to a monitor, manual launches (`bcon` or `sudo bcon`) default to `current`. The login service (such as `bcon@tty2.service`) defaults to `auto`.

| `resolution` | How bcon chooses |
|---|---|
| `"auto"` | Compare the current and preferred resolutions by pixel count (width × height). Use the larger one and keep the current one on a tie. |
| `"current"` | Keep the current resolution even if it is lower than the preferred one. |
| `"preferred"` | Use the monitor’s preferred resolution. |
| `"1920x1080"` | Set the width and height. Use `"1920x1080@60"` to request 60 Hz as well. |

**Current refers to the destination screen.** If it is inactive, bcon uses the last successful normal mode on that screen since it was connected. If neither is available, `auto` and `current` use the preferred resolution.

For example, when you first switch from a 1280×800 laptop panel to an inactive monitor that prefers 3840×2160, bcon tries 3840×2160 on the monitor.

If a requested resolution or refresh rate is unavailable, **only that screen falls back to `auto`.**

Set `rotation` to `0` (default), `90`, `180`, or `270` degrees clockwise. Specify the width and height before rotation.

## Connecting and disconnecting monitors

- **On connection**, bcon automatically switches to a newly available `primary` or a higher-priority external monitor. To switch manually, set `auto_switch = false` in `[display]`.
- **If you unplug the active screen**, bcon tries to return to the previous one even with automatic switching disabled. If no screen is available, bcon keeps your shell running and waits for reconnection.

Without a keyboard that can send F12, bcon keeps the current working display when a new one connects.

## Switching and confirming a display

To switch to the next monitor, **hold `Ctrl+Alt+Shift+P` for 2 seconds**. The delay prevents accidental switches.

If a confirmation prompt appears after a manual or automatic switch, release the keys and **press `F12` to confirm**. Press `Esc` or wait **15 seconds** to try to restore the previous display.

Replace `P` with `R` to try to restore the previous display or with `S` to try a less demanding mode. [View or change the shortcuts](keybinds.md#monitor-shortcuts).

If the screen is blank at startup, try `bcon --safe-mode`.
