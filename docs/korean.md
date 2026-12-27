# Korean display and input

To read Korean text in bcon, set up a font and stop there. **Experimental input** uses the Fcitx5 Hangul engine with the two-set (두벌식, Dubeolsik) layout. You can try it on a US keyboard.

These steps assume [bcon is installed](installation.md#supported-systems) on a local Linux console. The package names and examples were tested on Ubuntu Server 24.04 with Fcitx5 5.1.7.

## Display

```sh
sudo apt update
sudo apt install fonts-noto-cjk
```

In your [bcon config](configuration.md#config-file-locations), set `cjk` under `[font]`. Edit the existing section if you already have one.

```toml
[font]
cjk = "Noto Sans CJK KR"
```

For a serif face, use `Noto Serif CJK KR` from the same package. Use the family name to select the Korean face in the shared font collection. bcon uses one CJK font across languages, so this choice also affects shared Han characters.

Start a new bcon session. In Bash with a UTF-8 locale, run the following command. You should see 한글 입력. If you only need display, you're done.

```bash
printf '\ud55c\uae00 \uc785\ub825\n'
```

## Input

```sh
sudo apt install --no-install-recommends fcitx5 dbus-daemon fcitx5-hangul
```

In the same bcon config, set `ime = true` under `[terminal]`. Add the section only if it is missing.

```toml
[terminal]
ime = true
```

**[Set up your Fcitx5 profile](fcitx5-profile.md)** using `hangul`. The guide covers both fresh profiles and adding a method alongside Japanese. Start a new session with the updated settings.

## Try it

Run `cat` in bcon so the shell won't execute the text you type. Press `Ctrl+Space` to activate the input method. If you use several, [switch to Hangul](fcitx5-profile.md#switch-between-engines). Use lowercase letters.

1. Type `gksrmf` to get 한글. The last syllable is still being composed. Press `Backspace` once to get 한그, then type `f` to restore 한글.
2. Press `Space` and type `dlqfur`. You should see 한글 입력. The highlight marks the syllable you can still edit.
3. Press `Ctrl+Space` to return to Latin input. Type `abc` and press `Enter`. Check that `cat` repeats 한글 입력abc, with the final syllable intact.

![bcon showing 한글 입력 with 력 still being composed](../demo/ime/hangul.png)

For a longer example, switch back to Hangul and type `dkssudgktpdy` for 안녕하세요. Pressing `Enter` commits the last syllable **and sends the line**.

### Hanja

With Hangul active, type `gks` for 한. While 한 is still highlighted, press `F9` and select 韓 by its displayed number. Candidate order can vary.

![bcon showing the Hanja candidates for 한, with 韓 highlighted](../demo/ime/hanja.png)

Switch back to Latin input and press `Enter`. Check that `cat` repeats 韓, then press `Ctrl+C` to exit. The tests used a US layout. Dedicated Hangul and Hanja keys and three-set layouts were outside this test.
