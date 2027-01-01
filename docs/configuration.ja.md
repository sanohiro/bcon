# 設定

**[English](configuration.md)** | Japanese

## 設定ファイルの場所

| 起動方法 | 編集するファイル |
|---|---|
| 一般ユーザーで `bcon` を実行 | `~/.config/bcon/config.toml` |
| 付属の systemd サービス | `/etc/bcon/config.toml` |

一般ユーザーで起動すると、**ユーザー設定 → システム設定 → 既定値** の順に優先されます。付属のサービスは root で起動するため、ログインする人のユーザー設定は読み込みません。

## 設定ファイルの生成: `--init-config`

ユーザー設定とシステム設定は別ファイルで、どちらからでも作成できます。上書き前には確認が表示されます。

| 設定例 | ユーザー設定 | システム設定 |
|---|---|---|
| 標準 | `bcon --init-config=user` | `sudo bcon --init-config=system` |
| [日本語入力](installation.ja.md#japanese-input) | `bcon --init-config=user,jp` | `sudo bcon --init-config=system,jp` |
| Vim | `bcon --init-config=user,vim` | `sudo bcon --init-config=system,vim` |
| Emacs ＋ 日本語入力 | `bcon --init-config=user,emacs,jp` | `sudo bcon --init-config=system,emacs,jp` |

## 利用可能なプリセット

| プリセット | 説明 |
|---|---|
| `default`（省略可） | 標準のキー操作（コピーは Ctrl+Shift+C、貼り付けは Ctrl+Shift+V） |
| `vim` | Ctrl+Shift+U/D でスクロール |
| `emacs` | Alt+Shift+V/N でスクロール |
| `japanese` / `jp` | 日本語入力を有効にする（[Fcitx5 の設定](installation.ja.md#japanese-input)が必要） |

## 別の設定を試す

普段の設定を変えずに試すには、別のファイルを作成し、起動時に `BCON_CONFIG` で指定します。保存先は絶対パスか `~/` で指定できます。

```bash
bcon --init-config=~/test.toml,vim
BCON_CONFIG="$HOME/test.toml" bcon
```

指定したファイルを読み込める場合、そのファイルだけを使います。既定値だけで試すには `BCON_CONFIG=/dev/null bcon` を実行します。

## 設定とキーバインドの確認

```bash
bcon --check-config
bcon --list-keybinds
BCON_CONFIG="$HOME/test.toml" bcon --check-config
```

どちらのコマンドも端末画面を開かず、実行したユーザーの設定を読み込みます。システム設定だけを調べる場合は `BCON_CONFIG=/etc/bcon/config.toml` を指定してください。一覧には既定値から引き継いだキーも表示されます。`[]` は割り当てなしを表します。

TOML の構文や型の誤り、存在しない設定項目、未対応のキー名、画面の回転角や解像度の書式に誤りがあると、終了コードは 0 以外になります。モニターがその解像度に対応するかは確認しません。キーの重複や仮想端末切り替え（`Ctrl+Alt+F1`〜`F12`、Shift 併用時も含む）との競合は標準エラーに警告を出し、設定は読み込みます。操作モードによって同じキーを使い分けられるためです。

起動時、再読み込み時、上記の両コマンドで、bcon 内の割り当てを照合します。キーの別名や修飾キーの順序が違っても同じ操作として判定します。Vim・Emacs プリセットは bcon 用です。Emacs、Vim、tmux などの設定ファイルは読みません。

監視中の設定ファイルを保存すると、画面に反映結果が短く表示されます。エラー時は直前の設定を維持します。原因は同じ設定で `bcon --check-config` を実行すると確認できます。再読み込みに成功するとキーの変更はすぐに反映されます。画面プロファイルの変更には再起動が必要です。

## 直前または履歴のコマンド出力をコピーする

使う場合は `[keybinds]` に `copy_last_output = "ctrl+shift+alt+o"` などを追加します。全プリセットで既定は未割り当てです。`bcon --check-config` で割り当ての重複を確認できます。

`[keybinds]` で `copy_url = "ctrl+shift+g"` のように指定すると、現在のペインで見えている URL の一覧を開けます。既定では未割り当てです。数字の 1〜9 でコピー、左右キーまたはホイールでページ切り替え、Esc でキャンセルします。OSC 8 のリンクは表示名よりリンク先を優先します。外部アプリは起動しません。 通常のテキストでは HTTP、HTTPS、FTP、FTPS、SFTP、file の大文字・小文字を区別せず、コピー時は元の表記を保ちます。

`[mouse]` の `word_delimiters` に追加の区切り文字を指定できます。既定では空白で区切り、パスはまとめて選択できます。`select_quoted = true` で、一重または二重引用符に囲まれた部分をダブルクリックすると、引用符を除く中身を選択します。画面内で折り返した行にも対応します。`hide_when_typing = true` は文字入力時にマウスポインターを隠します。Shift 付きの文字も対象です。矢印、Ctrl・Alt・Super 付きの操作やドラッグ中は表示を維持し、移動、クリック、スクロールで再表示します。

履歴行のクリックはアプリに送信しません。履歴と現在の画面が両方見えている場合、現在の行へのクリックはアプリ内の位置に補正します。履歴を表示している間、ホイールとトラックパッドのスクロールは履歴操作に使います。

シェルが出力開始時に OSC 133 C、完了時に D を送る必要があります。現在のペインでこの区間のテキストをコピーし、自動折り返しをつなぎ、明示的な改行を残します。空の区間、終了前、代替画面、開始位置が履歴から消えた場合はクリップボードを変更しません。保持されているセルを読むため、後で同じ範囲が編集されるとコピー内容も変わります。最新画面では、次のコマンドが始まるまで直前の出力をコピーできます。

履歴では、コピーしたいコマンドのプロンプトを画面の先頭に合わせて同じ操作をします。シェルが OSC 133 A でプロンプトの位置も知らせる必要があります。ペインごとに最大 256 件の位置を記録し、ウィンドウ幅が変わると再計算します。画面先頭に対応する記録がなければ何もコピーしません。

## 履歴に目印を付ける

通常画面で次のコマンドを実行すると、現在の行に目印が付きます。長いログを出力する直前に使うと、後からその位置に戻れます。

```sh
printf '\033]1337;SetMark\007'
```

行が履歴に入ったら、`previous_prompt` と `next_prompt` で目印と OSC 133 のプロンプトを移動できます。どちらも既定は未割り当てです。目印はコマンド出力のコピー範囲を変更しません。履歴から行が消えると目印も消えます。

## 貼り付けとスクロールの設定

次の例は3つとも既定値を変更します。必要な項目だけ設定してください。同名の項目があれば値を書き換えます。

```toml
[terminal]
confirm_multiline_paste = true
scroll_on_input = false

[mouse]
paste_on_middle_click = false
```

- 通常の貼り付けと bracketed paste では、タブと改行以外の制御文字を空白に置き換えます。通常の貼り付けでは LF と CRLF を Enter に変換し、bracketed paste では改行をそのまま送ります。
- `confirm_multiline_paste` の既定は `false` です。有効にすると、通常の貼り付けに CR または LF が含まれるとき、末尾の改行だけでも送信を保留します。同じペインで5秒以内に同じ内容をもう一度貼り付けると送信します。Esc で中止できます。初回から bracketed paste が有効な場合と、検索欄への貼り付けは対象外です。確認中にクリップボードの内容、前景プロセスグループ、bracketed paste モードが変わると再確認します。
- `scroll_on_input` の既定は `true` です。`false` にすると、履歴を読んでいる間に入力や貼り付けをしても末尾に戻りません。入力はアプリに届きます。 アプリは `CSI ? 1011 l` で入力時の追従を一時停止し、`CSI ? 1011 h` で設定に戻せます。出力時は既定で履歴位置を保ちます。`CSI ? 1010 l` で画面の編集時に末尾に戻り、`CSI ? 1010 h` で既定に戻ります。検索、コピーモード、選択中は出力に追従しません。
- `paste_on_middle_click` の既定は `true` です。無効にしてもアプリへのマウスイベント通知は維持されます。

次の操作は全プリセットで未割り当てです。`[keybinds]` の使いたい項目を設定し、`bcon --check-config` で重複を確認してください。

| 設定例 | 操作 |
|---|---|
| `copy_path = "ctrl+shift+b"` | シェルの作業パスをコピーします。ローカルのパスを取得できない場合は OSC 7（file URL、kitty-shell-cwd URL または絶対パス）、OSC 9;9、OSC 1337 CurrentDir の報告値を使います。報告値はアプリが指定できるため、新規シェルの起動先には使いません。 |
| `paste_single_line = "ctrl+shift+e"` | 連続する改行やタブを空白1つにまとめ、端の改行やタブ、制御文字を除いて送ります。 |
| `toggle_last_tab = "ctrl+shift+a"` | 直前のタブと往復します。直前のタブが閉じていれば何もしません。 |
| `toggle_last_pane = "ctrl+shift+r"` | 同じタブ内で、現在も開いているペインのうち直前に使ったものに戻ります。再度押すと元のペインに戻ります。拡大中は拡大を維持し、未分割ならキーをアプリに渡します。 |
| `move_tab_left = "ctrl+alt+pageup"` | 現在のタブを左に1つ移動します。 |
| `move_tab_right = "ctrl+alt+pagedown"` | 現在のタブを右に1つ移動します。左右とも端で止まります。 |
| `toggle_split_orientation = "ctrl+alt+o"` | 選択中のペインを含む一番内側の分割を、比率を保って左右配置と上下配置で切り替えます。拡大中は変更しません。 |
| `equalize_splits = "ctrl+alt+e"` | 横または縦に並んだペインを同じ大きさにします。拡大中や、1 セルより小さくなるペインがある場合は変更しません。 |
| `clear_history = "ctrl+alt+k"` | 選択中のペインのスクロール履歴を消します。画面の内容は残ります。全画面アプリの実行中は何もしません。 |
| `history_file = "ctrl+alt+f"` | 選択中のペインの履歴と画面をテキストファイルとして `/tmp` に保存し、そのパスを入力します。本人だけが読めます。`less ` や `vim ` と打ってからキーを押し、Enter で開きます。Vim では `:e ` の後でも使えます。 |
| `detach_pane = "ctrl+alt+t"` | 分割中のペインを、実行中のプロセスとスクロール履歴を保ったまま右隣の新しいタブに移します。 |
| `join_tab_right = "ctrl+alt+h"` | 現在のタブが単一ペインなら、左隣のタブで選択中のペインの右側に移します。 |
| `join_tab_down = ["ctrl+alt+j"]` | 同じ条件で下側に移します。どちらの結合操作も分割できる広さが必要です。サービスモードでは双方の全ペインで同じログイン UID を確認できる場合に限ります。 |

## キーテーブル

プレフィックスキーの後に使うキーをまとめて定義します。アプリのショートカットを奪わずに、単キーで bcon を操作できます。テーブルを追加しない限り、キーは何も確保しません。

```toml
[key_tables.panes]           # 名前は自由。有効な間、画面に表示
enter = "ctrl+b"             # テーブルに入るキー。複数指定できます
pane_left = "h"
pane_right = "l"
resize_left = "shift+h"
resize_right = "shift+l"
equalize_splits = "e"

[key_tables.tabs]
enter = "ctrl+a"
once = true                  # 1 回操作したら抜ける
new_tab = "c"
next_tab = "n"
select_tab = ["1", "2", "3"]
```

- `[keybinds]` のすべての操作を使えます。ただし `display_next`、`display_restore`、`display_safe` は常に有効なので、テーブルには書けません。
- 有効な間は `[keybinds]` の代わりにテーブルのキーを使い、アプリにはキーを渡しません。時間制限はありません。画面の下にキーの一覧が出ます。
- `Esc` で抜けます。プレフィックスをもう一度押すと、抜けたうえでそのキーをアプリに送ります。検索、コピーモード、ラベル、通知パネルに入ったときも抜けます。
- `once = true` では、割り当てのないキーを押しても抜けます。

`[keybinds]` に `clear_defaults = true` と書くと、同じファイルで指定していない操作の割り当てをすべて外します。表示の 3 操作は残ります。bcon のキーをプレフィックスだけに絞りたいときに使い、`paste` など残したいものは同じファイルに書いてください。

## キーボード配列

設定した配列を XKB が読み込めないときは警告を記録し、bcon で指定したモデル、配列、バリアント、オプションをまとめて外して `/etc/default/keyboard` または `/etc/vconsole.conf` の XKB 設定を試します。入力した文字が想定と違うときは、パスワードを入力する前にサービスのログで採用された配列を確認してください。

## アプリへのキー情報の送信

アプリは `ESC =` または `CSI ? 66 h` でテンキーをアプリケーションモードにし、`ESC >` または `CSI ? 66 l` で解除できます。Num Lock がオフで修飾キーのない通常入力が対象です。専用矢印キーや Kitty の拡張キー報告には影響しません。

アプリから `CSI ? 8 l` でその端末へのキーリピートを停止し、`CSI ? 8 h` で再び許可できます。設定で無効にしたリピートは有効になりません。`CSI ? 1037 h` は通常の Delete を DEL（`0x7f`）に変更し、`CSI ? 1037 l` で既定の `CSI 3 ~` に戻します。修飾キー付きの Delete と Kitty の拡張キー報告は従来どおりです。

アプリは `CSI ? 67 h` で Backspace を BS（0x08）に切り替え、`CSI ? 67 l` で既定の DEL（0x7f）に戻せます。`CSI ? 4 m` で modifyOtherKeys の現在値を問い合わせ、応答をそのまま送って復元できます。

Kitty Keyboard Protocol のフラグ 4 を要求したアプリには、CSI u で報告する文字キーに Shift 後の文字や US 配列での物理キー情報を付けます。ショートカットの設定は不要です。フラグ 4 だけで通常の文字入力がエスケープシーケンスに変わることはありません。

## 日本語入力

[Fcitx5 を設定](installation.ja.md#japanese-input)し、`[terminal]` に `ime = true` を指定します。`jp` プリセットでは設定済みです。
日本語と英数字の切替には Fcitx5 の切替キー（通常は `Ctrl+Space`）を使います。

## 設定ファイル例

```toml
[font]
main = "JetBrains Mono"             # リガチャフォント推奨 (推奨フォント参照)
cjk = "Noto Sans CJK JP"           # またはフルパス: "/usr/share/fonts/.../X.ttf"
emoji = "Noto Color Emoji"
symbols = "Hack Nerd Font"
size = 16.0                          # フォントサイズ (px, デフォルト: 解像度から自動)
render_mode = "grayscale"           # 既定値。サブピクセル描画には "lcd" を指定

[keybinds]
# OSC 133 のプロンプトと SetMark の目印を移動。既定では割り当てなし
previous_prompt = "ctrl+shift+pageup"
next_prompt = "ctrl+shift+pagedown"
# copy_last_output = "ctrl+shift+alt+o"
# copy_url = "ctrl+shift+g"
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
screenshot = ["printscreen", "ctrl+shift+s"]
select_left = ["shift+left"]     # also select_right/up/down/home/end

[terminal]
scrollback_lines = 10000
smooth_scroll = true         # 半画面スクロールを動きで見せる
# inherit_cwd = true         # 一般ユーザーの直接起動で、分割・新規タブに前景のログインシェルの作業場所を引き継ぐ
# confirm_close_tab = true   # 複数ペインを含むタブの閉鎖は4秒以内に再押下。Esc で取消
# ime = true                 # 日本語入力を使う場合

[keyboard]
repeat_delay = 400           # キーリピート遅延 (ms)
repeat_rate = 30             # キーリピート間隔 (ms)、0 で無効
xkb_layout = "jp"            # XKB キーボードレイアウト
# numlock = true             # 起動時の NumLock。省略するとコンソールの状態を引き継ぐ
xkb_options = "ctrl:nocaps"  # XKB オプション (Caps Lock を Ctrl に)

[mouse]
word_delimiters = ""
select_quoted = false
hide_when_typing = false
hide_after_ms = 0           # ポインターを隠すまでの待ち時間（ミリ秒）。0 で無効。
speed = 1.0                  # カーソル速度倍率 (デフォルト: 1.0、4K では 1.5〜2.0 推奨)
natural_scroll = false       # タッチパッドの 2 本指スクロールの向きを逆にする
wheel_natural_scroll = false # マウスホイールの向きを逆にする
kinetic_scroll = true        # はじいた後も履歴を動かし続ける
# 加速、左利き、スクロール量などは「マウスとタッチパッドの設定」を参照

[display]
prefer_external = true       # 外部モニター優先 (HDMI/DP > 内蔵)
auto_switch = true           # 優先度の高いモニターを接続したときに切り替える
# resolution = "1920x1080"   # 必要な場合だけ、回転前の物理解像度を指定
rotation = 0                 # 時計回り: 0、90、180、270 度。変更後は再起動が必要

[drm]
device = "auto"              # "auto" は各 GPU を probe して接続中のディスプレイを自動選択
                             # または明示的パス: "/dev/dri/card1"

[notifications]
enabled = true               # OSC 9/99/777 通知を有効化 (デフォルト: true)
command_finish = "never"     # コマンドの終了を通知: "never"、"unfocused" (別のペイン、タブ、コンソールを見ているとき)、"always"
command_finish_after = 5     # この秒数以上かかったコマンドだけを通知

[paths]
screenshot_dir = "~/Pictures"
clipboard_file = ""          # 既定はメモリに保存

[appearance]
scrollbar = true             # 履歴を見ている間、右端に位置を表示
inactive_pane_opacity = 1.0  # 1.0 未満なら、選んでいないペインを薄く表示 (0.1〜1.0)
```

`command_finish` を使うには、シェルが OSC 133 でコマンドの開始と終了を伝える必要があります。fish 4 は標準で対応しています。ほかのシェルではシェル統合スクリプトを使ってください。

一般ユーザーで実行する場合は `paths.clipboard_file` に本人だけが読み書きできるファイルを指定できます。

<a id="クリップボードと画像転送の権限"></a>

クリップボードと画像転送は通常、設定不要です。アプリのアクセス権を変更する場合は[セキュリティ設定](permissions.ja.md)をご覧ください。

スクリーンショットは権限 0600 で保存します。root サービスでは、開いている全ペインと表示中の通知が同じ一般ユーザーに属するときに撮影できます。保存処理はそのユーザーの権限で実行し、`~` はそのホームを指します。保存先のディレクトリは事前に作成してください。

## ディスプレイ設定

モニターを選ぶ際は、VR ヘッドセットなど DRM が `non-desktop` と示す出力を除外します。

`[display]` はすべてのモニターに共通の設定です。画面ごとに変更する場合は、`bcon --list-modes` でモニター ID を確認してください。[モニターごとの設定例と優先順位](display-selection.ja.md)

解像度や回転を変更したら bcon を再起動します。`bcon@tty2.service` の場合は `/etc/bcon/config.toml` を編集し、作業を保存してから `sudo systemctl restart bcon@tty2` を実行します。

### 画面解像度

`resolution` を省略すると、起動方法によって既定値が変わります。

- **手動起動**（`bcon` または `sudo bcon`）では `current` を使います。現在の解像度を維持するため、仮想マシンでも解像度の切り替えによるウィンドウの拡大を防げます。
- **ログインサービス**（`bcon@tty2.service` など）では `auto` を使います。現在の解像度とモニターの推奨解像度を比べ、総画素数が多い方を選びます。同じなら現在のままです。

明示した設定が優先されます。たとえば手動起動でも解像度を自動選択するには、`[display]` で `resolution = "auto"` を指定します。

### 画面の回転

縦置きなら `rotation = 90` または `270` を指定します。既定のグレースケール描画は画面の向きに依存しません。`[font]` で `render_mode = "lcd"` を指定した場合は、回転後の配列に合わせて `lcd_subpixel`（`rgb`、`bgr`、`vrgb`、`vbgr`）を選びます。

### モニターの切替と復旧

`Ctrl+Alt+Shift+P` を 2 秒間長押しして次の画面に切り替えます。確認画面が出たら `F12` で確定します。[自動切替と復旧の手順](display-selection.ja.md#モニターの接続と切断)

### DRM デバイス選択

`device = "auto"` (デフォルト) は各 `/dev/dri/card*` を probe し、ディスプレイが接続されている GPU を自動選択します。明示的にデバイスを指定することも可能です:

```toml
[drm]
device = "/dev/dri/card1"    # 特定の GPU を使用
```

bcon がどのデバイスを使用しているか確認するには、起動ログを参照してください:

```bash
journalctl -u bcon@tty2 -e | grep "DRM"
```

```
DRM auto-detect: /dev/dri/card0 has no connected connectors, skipping
DRM auto-detect: /dev/dri/card1 has 1 connected connector(s), selected
DRM device: /dev/dri/card1 (auto-detected)
```

### Optimus ラップトップ (Intel + NVIDIA)

Optimus 環境では、NVIDIA GPU が存在してもディスプレイは通常 Intel iGPU 経由で出力されます。`device = "auto"` はこれを自動的に処理します — 接続中のディスプレイがない GPU はスキップされます。

`No connected connector found` エラーで bcon が起動しない場合、どの GPU にディスプレイが接続されているか確認してください:

```bash
# 利用可能な DRM デバイスを確認
ls -l /dev/dri/card*

# 各デバイスの GPU を確認
udevadm info -a /dev/dri/card0 | grep -i vendor
udevadm info -a /dev/dri/card1 | grep -i vendor
```

**NVIDIA GPU を直接使用したい場合**、カーネルモードセッティングを有効にしてください:

```bash
echo 'options nvidia-drm modeset=1' | sudo tee /etc/modprobe.d/nvidia-drm.conf
sudo update-initramfs -u
sudo reboot
```

それでも動作しない場合 (Optimus では一般的)、Intel iGPU を明示的に指定してください:

```toml
[drm]
device = "/dev/dri/card1"    # NVIDIA ではなく Intel iGPU を使用
```

## Nerd Fonts (アイコン表示)

**yazi**, **ranger**, **lsd**, **eza**, **fish** などでアイコンを表示するには Nerd Font が必要:

```bash
# Hack Nerd Font をダウンロード・インストール
sudo mkdir -p /usr/local/share/fonts
cd /usr/local/share/fonts
sudo curl -OL https://github.com/ryanoasis/nerd-fonts/releases/latest/download/Hack.tar.xz
sudo tar xf Hack.tar.xz && sudo rm Hack.tar.xz
sudo fc-cache -fv
```

`config.toml` で設定 — フォント名でもファイルパスでも指定可能:

```toml
[font]
symbols = "Hack Nerd Font"    # フォント名で指定 (推奨)
# symbols = "/usr/local/share/fonts/HackNerdFont-Regular.ttf"  # パスでも可
```

`symbols` フォントは Powerline グリフ (U+E000-U+F8FF) や Nerd Font アイコンのフォールバックとして使用されます。指定しない場合、bcon は fontconfig 経由でインストール済みの Nerd Font を自動検出します。

直後が空白のアイコンは本来の大きさで、それ以外は 1 セルに収めて表示します。`Mono` 版も使えます。縮小されたアイコンは、空きがあれば bcon が拡大します。

注: Powerline の区切り (E0B0-E0BF) とコミットグラフ用の記号 (F5D0-F60D) はフォントに関係なくプログラムでピクセルパーフェクトに描画されます。

## 推奨フォント

デフォルトの等幅フォント (DejaVu Sans Mono) は**リガチャ非対応**です。`=>` `->` `!=` `===` などのリガチャを有効にするには、リガチャ対応フォントをインストールしてください:

| フォント | リガチャ | インストール (Debian/Ubuntu) | 備考 |
|---------|---------|---------------------------|------|
| **JetBrains Mono** | `=>` `->` `!=` `<=` | `sudo apt install fonts-jetbrains-mono` | 普段使いにおすすめ — 可読性のバランスが良い |
| **FiraCode** | `=>` `->` `!=` `===` `>=` `\|>` ... | `sudo apt install fonts-firacode` | リガチャの種類が最も多い — デモ映えする |
| **Cascadia Code** | `=>` `->` `!=` `<=` | [GitHub releases](https://github.com/microsoft/cascadia-code/releases) | Microsoft 製コーディングフォント |

```toml
[font]
main = "JetBrains Mono"    # または "Fira Code"
```

## 太字と斜体

bcon はメインの等幅フォントと同じファミリーの太字・斜体・太字斜体を初回使用時に検索します。
`font.cjk` で描く全角文字には、同じファミリーの太字を使えます。太字斜体はその太字に傾きを加えます。
使いたい書体を Fontconfig が検索できる場所にインストールしてください。
対応する書体や文字がない場合や文字の送り幅が合わない場合は、従来どおり太さや傾きを合成します。追加の設定は不要です。

太さ (`wght`) だけを変更できる可変フォントでは、Fontconfig が選んだ名前付きインスタンスの太さを組版と描画で共通に使います。
Regular と Bold を使いたい場合は `cjk = "Noto Serif JP"` のようにファミリー名を指定してください。
ファイルパスを直接指定すると、そのファイルの既定の太さが使われます。書体によっては Thin などの細い文字になります。

## マウスとタッチパッドの設定

デスクトップ環境では、ポインティングデバイスの設定はコンポジターが受け持ちます。bcon は機器を直接読むため、設定も bcon にあります。`[mouse]` はマウス、トラックポイント、トラックボール、`[touchpad]` はタッチパッドに適用します。書かなかった項目は機器ごとの既定値になります。ファイルを保存するとすぐに反映され、行を消すと既定値に戻ります。

```toml
[mouse]
accel_speed = 0.3            # -1.0 (最も遅い) から 1.0 (最も速い)
accel_profile = "flat"       # 動かす速さによらず同じ距離を動く。"adaptive" は速く動かすほど加速
left_handed = true           # 左右のボタンを入れ替える
middle_emulation = true      # 左右の同時押しを中ボタンとして扱う
scroll_factor = 1.5          # スクロール量の倍率。0.1 から 10.0

[touchpad]
accel_speed = 0.3
scroll_factor = 0.7
click_method = "clickfinger" # 2 本指で押すと右クリック、3 本指で中クリック
disabled_on_external_mouse = true
```

| 項目 | セクション | 値 |
|------|------------|----|
| `accel_speed` | 両方 | `-1.0` から `1.0` |
| `accel_profile` | 両方 | `"adaptive"`、`"flat"` |
| `left_handed`、`middle_emulation` | 両方 | `true`、`false` |
| `scroll_factor` | 両方 | `0.1` から `10.0`。既定は `1.0` |
| `scroll_method` | 両方 | `"none"`、`"two_finger"`、`"edge"`、`"on_button_down"`。使える方式は機器によります |
| `scroll_button` | `[mouse]` | `"left"`、`"right"`、`"middle"`、`"side"`、`"extra"`。`"on_button_down"` のとき、押しながら動かすとスクロール |
| `scroll_button_lock` | `[mouse]` | `true` にすると、一度押すとスクロールを始め、もう一度押すと終わる |
| `click_method` | `[touchpad]` | `"button_areas"`、`"clickfinger"` |
| `tap_button_map` | `[touchpad]` | `"left_right_middle"`、`"left_middle_right"`。1、2、3 本指のタップの割り当て |
| `tap_and_drag`、`drag_lock` | `[touchpad]` | `true`、`false` |
| `disabled_on_external_mouse` | `[touchpad]` | `true` にすると、マウスの接続中はタッチパッドを無効にする。既定は `false` |

`tap_to_click`、`natural_scroll`、`disable_while_typing` は `[mouse]` に書き、タッチパッドに適用されます。`[mouse]` の `speed` は、加速を計算したあとの移動量にすべての機器で掛かります。

## フォントサイズ

既定では、画面の短い辺の画素数からフォントサイズを自動で決めます:

| 解像度 | サイズ |
|--------|--------|
| 1440p まで (FHD、QHD) | 16 px |
| 2880×1800 | 20 px |
| 2160p (4K) | 24 px |
| 2880p (5K) | 32 px |

モニタを切り替えると、サイズもそのモニタに合わせて変わります。すべてのモニタで同じサイズにするには、値を指定してください:

```toml
[font]
size = 20.0
```

`[appearance]` の `scale` を指定した場合も自動では変わりません。`size` に `scale` を掛けた値になり、`size` がなければ 16 px に掛けます。どちらも、変更後は bcon の再起動が必要です。

ランタイムでも `Ctrl+Plus` / `Ctrl+Minus` で変更可能です (`Ctrl+0` でリセット)。
