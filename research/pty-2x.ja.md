# PTY から大量のデータを受け取る速さ

2027-01-01、`2b68897` からの変更。写真を Kitty graphics で送ると、受け取る時間が大半を占めていた。

## 遅かった理由

カーネルが一度に渡すのは約4 KB で、読み取りバッファを大きくしても変わらない（[N_TTY](https://github.com/torvalds/linux/blob/master/drivers/tty/n_tty.c) の `N_TTY_BUF_SIZE`）。
4 KB ごとに、送り手、カーネルの中継役（kworker）、読み手の3者が交代する。順番待ちのたびに CPU が眠り、起こし直す時間のほうがコピーよりずっと長かった。

Parallels（2 vCPU）で 4.5 MB を受け取ると約 42 ms かかり、その間 CPU はほとんど休んでいた。最低優先度の無限ループを1本動かして CPU を眠らせないだけで 8 ms になった。
[前の記録](images-2x.ja.md)に「カーネルの上限」と書いたのは誤りだった。

## 読み方の比較

C の小さなプログラムで 4.5 MB を 64 KB ずつ書き、読むだけの時間を測った。中央値。

| 読み方 | VM（2 vCPU） | Docker（8 CPU） |
| --- | ---: | ---: |
| 読めなくなったら `poll` で待つ（bcon、foot） | 42 ms | 30〜34 ms |
| ブロックする `read` | 43 ms | 29 ms |
| 16回まで読み直す（Ghostty） | 45 ms | 29 ms |
| `FIONREAD` を見ながら `sched_yield`、常に | 10 ms | 17 ms |
| **同じ。直前に 2 KB 以上読めたときだけ、最大 100 µs** | 11 ms | 18 ms |
| pipe（1 MB）、socketpair | 2 ms | 2〜5 ms |

- `read` と `poll` は、カーネルの中継役が終わるのを眠って待つ。`FIONREAD` は待たないので、読み手の CPU が眠らない。
- `sched_yield` で譲るので、同じ CPU で送り手と中継役が動ける。譲らずに空回りすると、VM では速くならないか遅くなった。
- 条件を付けないと、送り手のほうが遅い `ls -lR` が 61 ms から 72 ms に遅くなった。条件を付けると差はない。
- 読み手がリアルタイム優先度だと効果がない。譲る相手が通常優先度なので、CPU が渡らない。

## bcon での変更

2 KB 以上の読み取りが続いて 64 KB に達したら、読み取りを通常優先度のスレッドに任せる。小刻みなスクロール用に以前からあるスレッドと同じもので、50 ms 静かなら終わる。
スレッドは上の方法で待ち、最大 64 KB にまとめてソケットで本体に渡す。溜まる量はソケットの容量までに限られる。

Parallels の bcon の中で、`OK` や問い合わせの返事が届くまでを測った。前後を交互に実行し、範囲は各回の中央値。

| 内容 | 前 | 後 |
| --- | ---: | ---: |
| 写真、RGBA のまま（11 MB） | 92〜178 ms | 33〜73 ms |
| 写真、PNG（4.5 MB） | 62〜94 ms | 34〜66 ms |
| 写真、zlib | 69〜101 ms | 32〜56 ms |

`cat` の日本語、色付き、英字の数 MB と `ls -lR` は、前後の差より回ごとの揺れのほうが大きい。遅くはなっていない。

テキストを流し続けたときの速さと、途中に挟んだ問い合わせに返事が届くまでの時間。ホストが空いていた回の値。

| 内容 | 前 | 後 | 返事の中央値 |
| --- | ---: | ---: | ---: |
| 英字 | 76 MB/s | 345 MB/s | 0.7 → 0.3 ms |
| 色付き | 75 MB/s | 222 MB/s | 0.5 → 0.8 ms |
| 日本語 | 96 MB/s | 331 MB/s | 0.5 → 0.4 ms |

ホストが混んでいた回は、前が 26〜48 MB/s、後が 32〜120 MB/s だった。リアルタイム優先度の本体でも傾向は同じ。
物理マシンでは測っていない。CPU を起こす時間が VM より短いので、伸びは小さいはずである。

## 他のターミナル

- [Ghostty](https://github.com/ghostty-org/ghostty/blob/4ec11bd/src/termio/Exec.zig): 集めるスレッドと解析するスレッドを分け、64 KB のバッファを4つ回す。1 KB 以上読めたら16回まで読み直し、さらに `poll` で最大 1 ms 待つ。macOS（1回 1 KB まで）で測って決めた値で、Linux では読み直しの効果がなかった。
- [WezTerm](https://github.com/wez/wezterm/blob/5bd1a6a/mux/src/lib.rs): 読むだけのスレッドが、1 MB のソケットで解析スレッドに渡す。
- [kitty](https://github.com/kovidgoyal/kitty/blob/2ce004b/kitty/child-monitor.c): 入出力専用のスレッドが 1 MB のバッファに読む。
- [Alacritty](https://github.com/alacritty/alacritty/blob/407c398/alacritty_terminal/src/event_loop.rs): 入出力スレッドが 1 MB のバッファに読み、64 KB ごとに画面のロックを放す。
- [foot](https://codeberg.org/dnkl/foot/src/commit/0f97371/terminal.c): 本体が 24 KB ずつ、最大10回読む。

`FIONREAD` と `sched_yield` で待つものは、この中にはなかった。

PTY を通さなければ桁違いに速い。Kitty graphics のファイル渡し（`t=f`、`t=t`）と共有メモリ（`t=s`）がそれで、bcon も対応している。同じマシンの中でしか使えない。
