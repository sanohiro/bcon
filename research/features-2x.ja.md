# 他のターミナルにあって bcon にない機能

2026-12-31 時点のソースで、操作の一覧と設定項目を突き合わせた。速度以外の候補を選ぶための記録。2027-01-01 から順に実装している。

比較したもの: [kitty](https://github.com/kovidgoyal/kitty/tree/2ce004b)、[Ghostty](https://github.com/ghostty-org/ghostty/tree/4ec11bd)、
[WezTerm](https://github.com/wez/wezterm/tree/5bd1a6a)、[foot](https://codeberg.org/dnkl/foot/src/commit/0f97371)、
[Alacritty](https://github.com/alacritty/alacritty/tree/407c398)、[Rio](https://github.com/raphamorim/rio/tree/e32b0f8)、
[tmux](https://github.com/tmux/tmux/tree/a274257)、[Zellij](https://github.com/zellij-org/zellij/tree/f9f665b)。
入力機器の設定は [niri](https://github.com/niri-wm/niri/blob/3f60840/niri-config/src/input.rs) と
[Sway](https://github.com/swaywm/sway/blob/199a213/sway/sway-input.5.scd) を見た。

操作名と設定名から拾った。名前に出ない機能は漏れている可能性がある。採用するときは、相手の実装と実際の動きを改めて読む。

## 入力

| 候補 | 他の実装 | 今の bcon |
| --- | --- | --- |
| 入力機器の設定 | niri、Sway: `accel_profile`、`click_method`、`drag`、`drag_lock`、`tap_button_map`、`left_handed`、`middle_emulation`、`scroll_method`、`scroll_button`、`scroll_factor` | 2027-01-01 に対応。`[mouse]` と新しい `[touchpad]` で設定する。トラックポイントだけの設定、三本指ドラッグ（タブ切り替えと重なる）、タッチパッドの完全な無効化は見送った |
| キーテーブル | Ghostty、WezTerm、kitty、tmux、Zellij | 2027-01-01 に対応。`[key_tables.名前]` と `keybinds.preset = "none"`。[要望 #156 の仕様と確認結果](keytables.ja.md) |
| 起動時の NumLock | niri、Sway | 2027-01-01 に対応。`keyboard.numlock` |
| プロンプト内をクリックしてカーソルを動かす | kitty、Ghostty `cursor-click-to-move` | 2027-01-01 に対応。`mouse.click_to_move`。`click_events` を宣言するシェルには位置を送り、ほかは矢印キーに直す |

Wayland のターミナルは入力機器の設定をコンポジターに任せられる。bcon は libinput を直接使うので、bcon に設定がなければ変える手段がない。

## 選択とコピー

| 候補 | 他の実装 | 今の bcon |
| --- | --- | --- |
| 矩形選択 | kitty、foot、Alacritty、WezTerm、tmux | 2027-01-01 に対応。`Ctrl+Alt+ドラッグ`（kitty、Ghostty と同じ）とコピーモードの `Ctrl+V`（Alacritty と同じ） |
| コピーモードの行選択 `V`、文字への移動 `f` `t` | Alacritty、tmux | 2027-01-01 に対応。`V`、`f` `F` `t` `T`、`;` `,`。折り返した行は全体を選ぶ（Alacritty と同じ） |
| ラベルで選ぶ（URL、パス、ハッシュ） | kitty hints、foot、WezTerm QuickSelect、Alacritty と Rio の Hint | 2027-01-01 に対応。`Ctrl+Shift+O`（foot、Alacritty と同じ）。パス、URL、ハッシュ、番号などを拾う。`Shift` を足すと貼り付けまで行う（WezTerm と同じ） |
| 履歴をページャーやエディタで開く | kitty、foot、Ghostty、Zellij | 2027-01-01 に対応。`history_file`。Ghostty の `write_scrollback_file:paste` と同じく、保存したファイルのパスを入力する。既定のキーはなし |

## タブ、ペイン、通知

| 候補 | 他の実装 | 今の bcon |
| --- | --- | --- |
| 番号でタブを選ぶ | kitty、Ghostty、WezTerm、tmux、Zellij、Alacritty | 2027-01-01 に対応。`Ctrl+Shift+P` → `1`〜`9`。`Alt+1`〜`Alt+9` は bash と zsh の数引数、WeeChat、irssi、ranger、nano と競合するため使わない |
| タブの名前を付ける | kitty、Ghostty、tmux、Zellij | 2027-01-01 に対応。`Ctrl+Shift+P` → `,`。入力欄は検索バーと共用なので日本語入力も使える |
| 長いコマンドの終了を知らせる | kitty、Ghostty、foot | 2027-01-01 に対応。`notifications.command_finish`。見ていないペイン、タブ、コンソールの分だけを既定で知らせる |
| 選んでいないペインを暗くする | kitty、Ghostty、WezTerm、tmux | 2027-01-01 に対応。`appearance.inactive_pane_opacity`。既定は kitty と同じく無効 |
| 分割をまとめて均等にする | Ghostty、tmux、Zellij | 2027-01-01 に対応。`equalize_splits`。既定のキーはなし |
| 履歴を消すキー | kitty、Ghostty、WezTerm、Alacritty、Rio | 2027-01-01 に対応。`clear_history`。画面は残す。既定のキーはなし |
| スクロール位置の表示 | kitty、Ghostty、WezTerm、foot、tmux | 2027-01-01 に対応。履歴を見ている間だけ右端に出る。`appearance.scrollbar` |

## 候補から外したもの

- 浮動ペイン、複数ペインへの同時入力、セッションの保存: 多重化ソフトの領域。永続化は tmux に任せる方針のまま。
- コマンドパレット、リモート制御、シェーダー、背景画像: 作業量に対して日常の操作への効果が小さい。
- 予測エコー: 前回の[入力の調査](input-2x.ja.md)で判断済み。
