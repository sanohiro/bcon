# キーバインド

**[English](keybinds.md)** | Japanese

## デフォルトキーバインド

| アクション | デフォルト | Vim | Emacs | 説明 |
|-----------|-----------|-----|-------|------|
| コピー | `Ctrl+Shift+C` | 同左 | `Ctrl+Shift+W` | 選択をクリップボードにコピー |
| ペースト | `Ctrl+Shift+V` | 同左 | `Ctrl+Shift+Y` | クリップボードからペースト |
| スクリーンショット | `PrintScreen` または `Ctrl+Shift+S` | 同左 | `PrintScreen` | PNG でスクリーンショット保存 |
| 検索 | `Ctrl+Shift+F` | 同左 | `Ctrl+Shift+S` | スクロールバック内検索 |
| コピーモード | `Ctrl+Shift+Space` | 同左 | `Ctrl+Shift+M` | Vim ライクコピーモード開始 |
| IME 連携 | `Ctrl+Shift+J` | `Ctrl+Shift+I` | `Ctrl+Shift+J` | bcon と Fcitx5 の連携をオン・オフ |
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
| 次のタブ | `Ctrl+PageDown` | 同左 | 同左 | 次のタブに切替 |
| 前のタブ | `Ctrl+PageUp` | 同左 | 同左 | 前のタブに切替 |

## 仮想コンソールの切替

`Ctrl+Alt` を押しながら `F1`〜`F12` で同じ番号の画面に切り替えます。`bcon@tty2` なら `Ctrl+Alt+F2` です。[元の画面に戻る方法とコマンド](installation.ja.md#3-bcon-の画面に切り替える)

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

- `Shift` を押しながら左ドラッグでテキストを選択し、`Shift+中クリック` で貼り付けます。アプリがマウスを使っている間も有効です。
- ホイールを左右に傾けるか、タッチパッドで 2 本指を左右に動かすと横スクロールできます。
- 3 本指の左右スワイプで bcon のタブを切り替えます。
- サイドボタンの動作はアプリによって異なります。ブラウザーでは「戻る」「進む」などに使えます。

## テンキー

NumLock がオンなら数字を入力でき、オフなら矢印キーなどとして使えます。たとえば、オフのときに `Ctrl` とテンキーの `PageDown` を押すと次のタブに切り替わります。
キーボード配列によっては、Shift を押している間だけ NumLock の動作が反転します。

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
