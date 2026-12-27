# Chinese display and input

To read Chinese text in bcon, set up a font and stop there. For **experimental input**, choose Pinyin for Simplified Chinese or Chewing (Zhuyin) for Traditional Chinese. Both work with a US keyboard.

These steps assume [bcon is installed](installation.md#supported-systems) on a local Linux console. The package names and examples were tested on Ubuntu Server 24.04 with Fcitx5 5.1.7.

## Display

```sh
sudo apt update
sudo apt install fonts-noto-cjk
```

In your [bcon config](configuration.md#config-file-locations), set `cjk` under `[font]`. Edit the existing section if you already have one.

```toml
[font]
cjk = "Noto Sans CJK SC"
```

| Preferred letterforms | Sans | Serif |
|---|---|---|
| Simplified Chinese | `Noto Sans CJK SC` | `Noto Serif CJK SC` |
| Traditional Chinese (Taiwan) | `Noto Sans CJK TC` | `Noto Serif CJK TC` |
| Traditional Chinese (Hong Kong) | `Noto Sans CJK HK` | `Noto Serif CJK HK` |

Use the family name to select a face in the shared font collection. bcon uses one CJK font across languages. Switching input methods leaves the font unchanged, and changing fonts does not convert 中国 to 中國.

Start a new bcon session. In Bash with a UTF-8 locale, run the following command. You should see 中国 中國. If you only need display, you're done.

```bash
printf '\u4e2d\u56fd \u4e2d\u570b\n'
```

## Input

Choose **one** of the following commands, or run both if you use both methods.

### Pinyin

For Simplified Chinese, install the Pinyin engine. Check the [font setup](#display) first if needed.

```sh
sudo apt install --no-install-recommends fcitx5 dbus-daemon fcitx5-pinyin
```

If you only need Pinyin, [enable Fcitx5](#enable-fcitx5) next.

### Zhuyin

For Traditional Chinese, install Chewing with its standard Zhuyin keyboard. Check the [font setup](#display) first if needed.

```sh
sudo apt install --no-install-recommends fcitx5 dbus-daemon fcitx5-chewing
```

### Enable Fcitx5

In your [bcon config](configuration.md#config-file-locations), set `ime = true` under `[terminal]`. Add the section only if it is missing.

```toml
[terminal]
ime = true
```

**[Set up your Fcitx5 profile](fcitx5-profile.md)** using `pinyin` or `chewing`. The guide covers both fresh profiles and adding a method alongside Japanese. Start a new session with the updated settings.

## Try it

Run `cat` in bcon so the shell won't execute the text you type. Press `Ctrl+Space` to activate the input method. If you use several, [switch to Pinyin or Chewing](fcitx5-profile.md#switch-between-engines). Type the keys below individually. Candidate order can vary with your dictionary and input history.

### Pinyin example

1. Type `nihao`. If 你好 is highlighted, press `Space`. Otherwise press the number next to 你好.
2. Type `zhongguo` and select 中国 the same way. You should see 你好中国.
3. To try paging, type `zhong`. Use `=` for the next page, `-` for the previous page and `Esc` to cancel. On the tested setup, `PageDown` and `PageUp` went to the application.

![bcon showing committed 你好 and the Pinyin candidates for zhong guo, with 中国 highlighted](../demo/ime/pinyin.png)

### Zhuyin example

1. Type `su3cl3` (ㄋㄧˇ ㄏㄠˇ). Press `Down` to see alternatives, choose 你好 by number, then press `Enter` to commit it.
2. Type `5j/`, press `Space` for the first tone, then type `eji6` (ㄓㄨㄥ ㄍㄨㄛˊ). Press `Enter` to commit 中國. You should see 你好中國.

![bcon showing Chewing candidates 你好 and 妳好](../demo/ime/chewing.png)

With either method, press `Ctrl+Space` to return to Latin input. Type `abc` and press `Enter`. Check that `cat` repeats the complete line, including `abc`, then press `Ctrl+C` to exit.

Other input methods, including Cangjie and Wubi, and dedicated keyboard keys were outside this test.
