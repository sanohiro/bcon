# Kitty Graphics Protocol — 実装状況

bcon の [Kitty Graphics Protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) 実装状況を他のターミナルと比較します。

最終更新: 2026-12-19

## 転送モード

| モード | キー | bcon | kitty | Ghostty | WezTerm |
|--------|------|------|-------|---------|---------|
| Direct (base64インライン) | `t=d` | Yes | Yes | Yes | Yes |
| ファイルパス | `t=f` | Yes | Yes | Yes | Yes |
| 一時ファイル | `t=t` | Yes | Yes | Yes | Yes |
| 共有メモリ | `t=s` | Yes | Yes | Yes | Yes |

一般ユーザーでログインすると、systemd のログインコンソールでも上記の転送方式をすべて使えます。[画像転送の設定](permissions.ja.md)

ファイルと共有メモリは 1 件につき 256 MiB までです。`O` で開始位置、`S` で読み取るバイト数を指定できます。生の画素データは展開後のサイズが画像の寸法と形式に一致する必要があります。

- **ファイル（`t=f`）** は削除しません。`allow_kitty_remote = false` の場合は、`/tmp`、`/dev/shm`、`/run/user/<uid>` 配下の本人専用ディレクトリにある本人所有のファイルだけを読み取れます。
- **一時ファイル（`t=t`）** は上記の一時ディレクトリ内で本人が所有し、パスに `tty-graphics-protocol` を含む場合に限り、読み取り後の削除対象になります。
- **共有メモリ（`t=s`）** は本人所有のものだけを開き、読み取り後に名前を削除します。

ファイル読み取りは全ペインで同時に 8 件までです。要求元のペインだけが最大 5 秒待ちます。

## アクション

| アクション | キー | bcon | kitty | Ghostty | WezTerm |
|-----------|------|------|-------|---------|---------|
| 送信のみ | `a=t` | Yes | Yes | Yes | Yes |
| 送信+表示 | `a=T` | Yes | Yes | Yes | Yes |
| 表示 | `a=p` | Yes | Yes | Yes | Yes |
| クエリ | `a=q` | Yes | Yes | Yes | Yes |
| 削除 | `a=d` | Yes | Yes | Yes | 部分的 |
| フレームデータ | `a=f` | Yes | Yes | No | Yes |
| アニメーション制御 | `a=a` | Yes | Yes | No | 部分的 |
| フレーム合成 | `a=c` | Yes | Yes | No | Yes |

## 削除ターゲット (`a=d`)

| 対象 | キー | bcon | kitty | Ghostty | WezTerm |
|------|------|------|-------|---------|---------|
| 全画像 | `d=a/A` | Yes | Yes | Yes | Yes |
| ID指定 | `d=i/I` | Yes | Yes | Yes | Yes |
| 番号指定 | `d=n/N` | Yes | Yes | Yes | No |
| カーソル位置 | `d=c/C` | Yes | Yes | Yes | No |
| セル座標 | `d=p/P` | Yes | Yes | Yes | No |
| 列指定 | `d=x/X` | Yes | Yes | Yes | No |
| 行指定 | `d=y/Y` | Yes | Yes | Yes | No |
| Z-index指定 | `d=z/Z` | Yes | Yes | Yes | No |
| ID範囲 | `d=r/R` | Yes | Yes | Yes | No |
| アニメーションフレーム | `d=f/F` | Yes | Yes | Yes | No |

bcon は `r` で指定した1フレームだけを削除します。省略時は先頭、末尾を超える場合は最後を対象にします。残り1枚で d=f を送ると画像は残り、d=F では配置ごと削除します。

## 画像管理

| 機能 | bcon | kitty | Ghostty | WezTerm |
|------|------|-------|---------|---------|
| ストレージ方式 | テクスチャキャッシュ (HashMap) | アウトオブバンド (verstable hashmap) | アウトオブバンド (Pin追跡) | セル付加方式 |
| スクロール追跡 | Yes (絶対行座標) | Yes (行オフセット) | Yes (Pin) | Yes (セル内蔵) |
| Z-order | Yes (2パス描画) | Yes (3パス) | Yes (3レイヤー) | Yes (z-indexソート) |
| Unicode placeholder | Yes (U+10EEEE) | Yes | Yes | No |
| ストレージ上限 | 128テクスチャ | 320MB | 320MB | 320MB |
| 画面クリア (`ESC[2J`) で画像削除 | Yes | Yes | Yes | Yes |

## 画像フォーマット

| フォーマット | キー | bcon | kitty | Ghostty | WezTerm |
|-------------|------|------|-------|---------|---------|
| RGBA (32bpp) | `f=32` | Yes | Yes | Yes | Yes |
| RGB (24bpp) | `f=24` | Yes | Yes | Yes | Yes |
| PNG | `f=100` | Yes | Yes | Yes | Yes |

## その他の機能

| 機能 | bcon | kitty | Ghostty | WezTerm |
|------|------|-------|---------|---------|
| チャンク転送 (`m=1`) | Yes | Yes | Yes | Yes |
| zlib圧縮 (`o=z`) | Yes | Yes | Yes | Yes |
| Zstandard圧縮 (`o=s`、`o=p`) | Yes | Yes (未リリースの1.0.0) | No | No |
| レスポンス (`q=0/1/2`) | Yes | Yes | Yes | Yes |
| カーソル移動 (`C=0/1`) | Yes | Yes | Yes | Yes |
| セル内オフセット (`X`, `Y`) | Yes | Yes | Yes | ? |
| 表示サイズ (`c`, `r`) | Yes | Yes | Yes | ? |
| 相対配置 (`P`, `Q`) | Yes | Yes | Yes | No |

## 文字とスクロール

文字の上書きや行の消去では Kitty 画像を維持します。画像を消すには Kitty の削除コマンドか画面消去 `CSI 2 J` を使います。上下のスクロール範囲に収まる通常の画像は文字と一緒に移動し、範囲を外れた部分だけが切り取られます。境界をまたぐ画像は移動しません。

`C=1` を指定すると画像を配置してもカーソルは移動しません。画像は文字と一緒にスクロールし、履歴にも残ります。

## 既知の制限

- Unicode プレースホルダーの仮想配置を相対配置の親に指定すると `ENOPARENT` を返します。
- Z<0 画像: 画像領域上のテキスト背景が黒くなる（LCDサブピクセルレンダリングの制約、kitty でも同様）

## テストスイート

bcon 上でテストを実行:

```bash
python3 tests/generate-test-images.py
bash tests/kitty-graphics-test.sh
```

26テスト: 表示、削除（全ターゲット）、スクロール追跡、オーバーレイ、Z-order、セルオフセット、相対配置、ID範囲削除、クリック時の永続性。
