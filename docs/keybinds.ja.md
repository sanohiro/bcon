# キーバインド

**[English](keybinds.md)** | Japanese

## デフォルトキーバインド

| アクション | デフォルト | Vim | Emacs | 説明 |
|-----------|-----------|-----|-------|------|
| コピー | `Ctrl+Shift+C` | 同左 | `Ctrl+Shift+W` | 選択をクリップボードにコピー |
| ペースト | `Ctrl+Shift+V` | 同左 | `Ctrl+Shift+Y` | クリップボードからペースト |
| スクリーンショット | `PrintScreen` | 同左 | 同左 | PNG でスクリーンショット保存 |
| 検索 | `Ctrl+Shift+F` | 同左 | `Ctrl+Shift+S` | スクロールバック内検索 |
| コピーモード | `Ctrl+Shift+Space` | 同左 | `Ctrl+Shift+M` | Vim ライクコピーモード開始 |
| フォント拡大 | `Ctrl+Plus` | 同左 | 同左 | フォントサイズ拡大 |
| フォント縮小 | `Ctrl+Minus` | 同左 | 同左 | フォントサイズ縮小 |
| フォントリセット | `Ctrl+0` | 同左 | 同左 | フォントサイズリセット |
| スクロールアップ | `Shift+PageUp` | `Ctrl+Shift+U` | `Alt+Shift+V` | 上にスクロール |
| スクロールダウン | `Shift+PageDown` | `Ctrl+Shift+D` | `Alt+Shift+N` | 下にスクロール |
| 通知パネル | `Ctrl+Shift+N` | 同左 | 同左 | 通知パネルの開閉 |
| 通知ミュート | `Ctrl+Shift+M` | 同左 | `Alt+Shift+M` | トースト通知のミュート切替 |
| 右に分割 | `Ctrl+Shift+Enter` | 同左 | 同左 | ペインを水平分割 |
| 下に分割 | `Ctrl+Shift+D` | `Ctrl+Shift+\` | `Ctrl+Shift+D` | ペインを垂直分割 |
| ペイン閉じる | `Ctrl+Shift+W` | 同左 | `Alt+Shift+W` | アクティブペインを閉じる |
| ペイン移動 | `Ctrl+Shift+Arrow` | `Ctrl+Shift+H/J/K/L` | `Ctrl+Shift+Arrow` | ペイン間のフォーカス移動 |
| ペインリサイズ | `Ctrl+Shift+Alt+Arrow` | `Ctrl+Shift+Alt+H/J/K/L` | `Ctrl+Shift+Alt+Arrow` | アクティブペインのリサイズ |
| ペインズーム | `Ctrl+Shift+Z` | 同左 | 同左 | ペインズーム切替 |
| 新規タブ | `Ctrl+Shift+T` | 同左 | 同左 | 新しいタブを開く |
| タブ閉じる | `Ctrl+Shift+Q` | 同左 | 同左 | アクティブタブを閉じる |
| 次のタブ | `Ctrl+Shift+PageDown` | 同左 | 同左 | 次のタブに切替 |
| 前のタブ | `Ctrl+Shift+PageUp` | 同左 | 同左 | 前のタブに切替 |

## モニター操作

いずれも 4 つのキーを **2 秒間長押し**します。[確認画面](display-selection.ja.md#手動切替と表示の確認)が出たら、キーを離して `F12` で確定します。`Esc` または 15 秒経過で元の表示への復帰を試みます。

| キー | 操作 | `[keybinds]` の設定名 |
|---|---|---|
| `Ctrl+Alt+Shift+P` | 次のモニターに切り替える | `display_next` |
| `Ctrl+Alt+Shift+R` | 直前のモニターと表示モードへの復帰を試みる | `display_restore` |
| `Ctrl+Alt+Shift+S` | モニターを再検出し、負荷の低い表示モードを試す | `display_safe` |

`[keybinds]` で各設定に `[]` を指定すると、その操作を無効にできます。

## テキスト選択

コピーモード以外では、`Shift+矢印` と `Shift+Home/End` でカーソル位置から
テキストを選択できます。代替スクリーンを使うフルスクリーンアプリ
（Neovim、Emacs、less など）の実行中は、これらのキーをアプリに渡します。
その間の選択にはコピーモードを使ってください。

| 操作 | 設定キー | デフォルト |
|------|----------|------------|
| 左 / 右へ選択 | `select_left` / `select_right` | `Shift+Left` / `Shift+Right` |
| 上 / 下へ選択 | `select_up` / `select_down` | `Shift+Up` / `Shift+Down` |
| 行頭 / 行末まで選択 | `select_home` / `select_end` | `Shift+Home` / `Shift+End` |

空配列を設定すると、そのキーを常にアプリに渡します。

```toml
[keybinds]
select_left = []
```

## マウス操作

マウス追跡を有効にしたアプリには、2つのサイドボタンの入力が届きます。クリック時の動作はアプリが決めます。たとえばブラウザーでは「戻る」「進む」に使えます。ホイールを左右に傾けるか、タッチパッドで2本の指を左右に動かすと横スクロールできます。3本指の左右スワイプでは bcon のタブが切り替わります。

アプリがマウスを使っている間も、`Shift` を押しながら左ボタンでドラッグするとテキストを選択できます。`Shift+中クリック` で貼り付けます。

SGR 形式では、サイドボタンのコードは `128` と `129` です。押すと末尾が `M`、離すと `m` のイベントが届きます。横スクロールは左が `66`、右が `67` で、1ステップにつき `M` のイベントが1回届きます。セル座標（モード `1006`）でもピクセル座標（モード `1016`）でもコードは同じです。

## テンキー

NumLock が OFF のとき、テンキーの矢印・Home・End・PageUp・PageDown・Insert・Delete
は独立した同名のキーと同じように動作し、bcon のキーバインドにも使えます。
NumLock が ON のときは数字を入力します。追加設定は不要です。
動作は XKB レイアウトが選ぶキーシンボルに従います。レイアウトによっては
Shift を押すと NumLock の動作が一時的に反転します。

## カスタムキーバインド

1つのアクションに複数のキーを割り当て可能:

```toml
[keybinds]
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
```

## コピーモードキー (Vim ライク)

`Ctrl+Shift+Space` (デフォルト) でコピーモードに入り、キーボードでテキストをナビゲーション・選択できます。

| キー | アクション |
|-----|----------|
| `h/j/k/l` | カーソル移動 |
| `w/b` | 単語前方/後方 |
| `0/$` | 行頭/行末 |
| `g/G` | バッファ先頭/末尾 |
| `v` | 選択開始/切り替え |
| `y` | ヤンク (コピー) して終了 |
| `/` | 検索 |
| `Esc` | コピーモード終了 |
