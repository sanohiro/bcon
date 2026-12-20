# Windows Terminal 調査に使った bcon の再現実験

[判断と実装順](windows-terminal.ja.md) ・ [VT と入力](windows-terminal-vt.ja.md)

2026-12-19、Linux x86-64。bcon `ebd7d4c` の内部関数に同じ入力を与えた。Windows での実行、実機のキーボード入力、画面のピクセル比較は含まない。差があった場合の表示はこの版の観測値であり、将来の正解として固定しない。

| 観測 | 結果 | 判定できる範囲 |
|---|---|---|
| 検索後に同じ行の左半分を書き換え、次へ進む | `hit hit` の先頭を CR と `---` で置換。移動後も [0,3) と [4,7) の両方が表示用の一致範囲に残り、Enter で後者だけになる | 古い結果の再利用。リサイズや履歴追い出しを伴わず再現 |
| Fira Code で連続と単独のシェーピング | `->` はグリフ ID 1186,1458 と 1221,1580。ほかに `!=`、`==`、`=>`、`<=`、`ffi` で差があり、`ab` は同じ | 履歴表示で行整形を省く影響の候補。単独整形は比較対照。履歴の FreeType 出力そのものは測っていない |
| Kitty のフラグ 11 と 15 で Shift+A | どちらも `ESC [ 97 ; 2 u`（空白は説明用） | 同じ基底キーとテキストを渡した変換関数の出力。物理配列や IME は含まない |
| 12 本の入力を各バイト境界で二分 | 合計 350 通りで一括投入と一致 | 画面セル、カーソル行列、SGR、Kitty フラグ、同期中か、履歴行数、画像配置数。応答バイト、タイトル、CWD、画像の内容、途中の提示回数は対象外 |

## 行整形のコスト

[B・shaper.rs L349–389](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/shaper.rs#L349-L389) の release テストを各フォントで 5 回実行した中央値。100 列の混在テキストを循環させた 1 行あたりの時間。行数は作業集合の大きさ。32 行は 30 万回、残りは各 6000 回のループ。行が増えると二世代キャッシュから追い出されやすい。すべての行がミスしたという意味ではない。

| フォント | 32 行 | 300 行 | 600 行 |
|---|---:|---:|---:|
| DejaVu Sans Mono | 0.309 µs | 0.704 µs | 2.275 µs |
| Fira Code | 0.309 µs | 1.008 µs | 4.231 µs |

Fira Code の 600 行条件を 60 行に単純換算すると約 0.25 ms。履歴の展開、フォールバック、ラスタライズ、GPU、表示待ちは含まない。履歴の行を毎回全展開してよい根拠にはならない。

## 再現方法

bcon のビルド環境を用意し、リポジトリ直下で実行する。検証用の Rust は下記 4 ブロックを掲載順に使う。指定版の一時コピーだけに挿入する。フォントは [Ghostty がテストに使う Fira Code](https://github.com/ghostty-org/ghostty/blob/90c60853de95b1131cb560f443e429b22950bf1f/pkg/freetype/res/FiraCode-Regular.ttf) を使用。SHA-256 は `5992ab9640e2df491b2f609467b1de60e8bc39b2c28db184342a0592d98f6117`。

```bash
set -eu
export BCON_FONT="$(realpath /path/to/FiraCode-Regular.ttf)"
tmp=$(mktemp -d)
git archive ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d | tar -x -C "$tmp"
python3 - "$tmp" <<'PY'
import pathlib, re, sys
doc = pathlib.Path("docs/windows-terminal-probes.ja.md").read_text()
blocks = re.findall(r"^```rust\n(.*?)^```$", doc, re.M | re.S)
assert len(blocks) == 4
for name, pos, code in [
    ("terminal/mod.rs", 4051, blocks[0]+blocks[1]),
    ("input/evdev.rs", 1614, blocks[2]),
    ("font/shaper.rs", None, blocks[3]),
]:
    path = pathlib.Path(sys.argv[1], "src", name)
    lines = path.read_text().splitlines(True)
    lines.insert(pos or len(lines), "\n"+code)
    path.write_text("".join(lines))
PY
cd "$tmp"
cargo test --locked --bin bcon wt_ -- --nocapture
for font in "$BCON_FONT" /usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf
do
    for i in 1 2 3 4 5
    do
        BCON_FONT="$font" cargo test --release --locked --bin bcon bench_shaped_rows -- --ignored --nocapture
    done
done
```

### 入力を二分する

```rust
#[test]
fn wt_cuts() {
    let mut total = 0;
    for s in [
        "日本語e\u{301}👩‍💻🇯🇵❤️ABC",
        "ab\x1b[4:3;38:2::10:20:30m赤\x1b[mZ",
        "A\x1b]8;id=x;https://example.org\x1b\\link\x1b]8;;\x07B",
        "\x1b]2;日本語\x1b\\A\x1b]7;file:///tmp\x07B",
        "A\x1bP$qm\x1b\\B\x1bP+q544e\x1b\\C",
        "\x1b[?2026h日\x1b[?2026l\x1b[?2026h本\x1b[?2026l",
        "\x1b[>1uA\x1b[?1049h\x1b[>3uB\x1b[?1049lC",
        "\x1b[2;3rabc\r\nXYZ\r\n123\r\n日本語\x1b[r",
        "\x1b(0lqqk\x1b(B\x1b[2b\x1b[6n.",
        "A\x1b[?25l\x1b[?25$p\x1b[?25hB\x1b[18t",
        "A\x1b_Ga=q,i=1,s=1,v=1,f=24;AAAA\x1b\\B",
        "A\x1bPq#1;2;100;0;0~\x1b\\B",
    ] {
        let run = |i| {
            let mut t = Terminal::new(10, 4).unwrap();
            let (a,b) = s.as_bytes().split_at(i);
            feed_output(&mut t, a);
            if !b.is_empty() { feed_output(&mut t, b); }
            let g = &t.grid;
            ((0..4).map(|r| format!("{:?}", g.screen_row(r))).collect::<Vec<_>>(),
             g.cursor_row, g.cursor_col, g.pen_sgr(), g.keyboard.kitty_flags,
             g.synchronized_update(), g.scrollback_len(), g.image_placements.len())
        };
        let expected = run(s.len());
        for i in 1..s.len() {
            total += 1;
            assert_eq!(run(i), expected, "{s:?} at {i}");
        }
    }
    println!("{total} cuts");
}
```

### 検索後の上書き

```rust
#[test]
fn wt_search() {
    let mut t = Terminal::new(10, 4).unwrap();
    feed_output(&mut t, b"hit hit");
    t.start_search();
    t.search.as_mut().unwrap().query = "hit".into();
    t.submit_search();
    feed_output(&mut t, b"\r---");
    t.search.as_mut().unwrap().next_match();
    println!("after edit {:?} {:?}",t.search.as_ref().unwrap().matches,t.get_search_matches_for_display_row(0));
    t.submit_search();
    println!("after Enter {:?}",t.search.as_ref().unwrap().matches);
}
```

### Kitty キーの送信

```rust
#[test]
fn wt_keyboard() {
    let key = xkb::Keysym::new(97);
    for flags in [11, 15] {
        let cfg = KeyboardConfig { kitty_flags: flags, ..KeyboardConfig::default() };
        let out = keysym_to_bytes_with_mods(key, "A", false, false, true, &cfg);
        println!("{flags} {:?}", String::from_utf8(out).unwrap());
    }
}
```

### 同一行と単独文字の比較

```rust
#[test]
fn wt_pairs() {
    let data = crate::load_test_font().unwrap();
    let mut shaper = TextShaper::new(&data, 0).unwrap();
    for sample in ["->", "!=", "==", "=>", "<=", "ffi", "ab"] {
        let row = |s: &str| {
            let mut g = Grid::new(10, 2);
            for c in s.chars() { g.put_char(c); }
            g
        };
        let together = shaper.shape_line(&row(sample),0)[..sample.len()].to_vec();
        let alone: Vec<_> = sample.chars().map(|c| shaper.shape_line(&row(&c.to_string()),0)[0]).collect();
        println!("{sample} {together:?} {alone:?}");
    }
}
```
