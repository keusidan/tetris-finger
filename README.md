# tetris-finger

[solution-finder](https://github.com/knewjade/solution-finder)（knewjade 氏, MIT）の
パーフェクトクリア探索を Rust で書き直したものです。
現時点では **`path` コマンド**（パターンから組めるパフェ手順をすべて列挙）を実装しています。

- コマンドライン引数・入力ファイル形式・CSV 出力形式は solution-finder の `path` と互換です。
  `java -jar sfinder.jar path ...` を `tetris-finger path ...` に置き換えるだけで動きます。
- 出力される解の集合は solution-finder と一致することを差分テストで確認しています（後述）。

## 使い方

```bash
cargo build --release
./target/release/tetris-finger path -fp input/field.txt -p 'LJITZSTSJZ' -o output/path.csv
# => output/path_unique.csv
```

| オプション | 説明 |
|---|---|
| `-fp, --field-path` | フィールドファイル（1 行目が消去ライン数、以降は上から下へ `_`=空き / それ以外=ブロック） |
| `-c, --clear-line` | 消去ライン数（ファイルの指定より優先、1〜10） |
| `-p, --patterns` / `-pp, --patterns-path` | ミノ順パターン（`;` 区切り / ファイルは 1 行 1 パターン） |
| `-H, --hold` | `use`（既定）/ `avoid` |
| `-d, --drop` | `softdrop`（既定）/ `harddrop` / `softdrop180` |
| `-K, --kicks` | `srs`（既定）/ `nokicks` / `@ファイル`（solution-finder の `.properties` 形式） |
| `-o, --output-base` | 出力ベース名（`xxx.csv` → `xxx_unique.csv`） |
| `-th, --threads` | スレッド数（0 以下で全コア） |
| `-lp, --log-path` | ログファイル |

パターン構文は solution-finder と同じです: `TIJLOSZ`, `*`, `*p7`, `*!`, `[SZ]`, `[^T]`, `[TIJ]p2`, `[TIJ]!`。

CSV の各行は 1 つの解で、`ミノ,回転,x,y` を組み立て順に `;` で並べたものです
（座標はそのミノを置く時点の盤面基準、回転は `0`/`R`/`2`/`L`）。
solution-finder はミノ順と無関係な組み立て順を出力しますが、tetris-finger は
**入力パターンのミノ順（ホールド込み）で実際に組める順**で出力します。

### まだ実装していないもの

`--tetfu`（テト譜入力）、`--format html` などの他形式、`--max-layer 2`（minimal）、
`--reserved`、T スピン系の `--drop`、`percent` / `setup` / `ren` などの他コマンド。
指定するとエラーメッセージを出して終了します。

## しくみ

```
src/
  piece.rs    ミノ・回転・形状。同じブロックを占める回転の同一視（solution-finder の MinoShifter 相当）
  kicks.rs    回転法則。SRS はオフセット表から導出、.properties のキック定義も読み込み可
  field.rs    盤面。行優先 u128（探索用、元座標）と列優先 [u32; 10]（移動判定用、ライン消去後）
  pattern.rs  ミノ順パターン。列挙せずに小さなオートマトンとして辿る（*p7*p7 でもメモリ不要）
  reach.rs    到達判定。ビットボードの塗りつぶし（後述）
  pack.rs     空きマスを埋めるミノ集合の列挙（完全被覆）
  buildup.rs  ミノ集合を、パターンのミノ順とホールドで実際に積めるかの判定
  path.rs     path コマンド本体（rayon で並列化）
```

1. **ミノ集合の列挙（pack.rs）**: 「一番下・左の空きマスを覆うミノ」を順に選ぶ完全被覆探索。
   途中のラインが先に消える前提で行をまたぐミノ（solution-finder の separable mino）も扱います。
   ライン消去の順序が循環して成立しない組は、2 つ目の該当ミノを置いた時点で枝刈りします。
2. **組み立て判定（buildup.rs）**: まず「ミノ順を無視すればどこかの順で積めるか」を
   部分集合ごとにメモ化して判定し、積めない集合（大半）を早期に捨てます。
   次に「置いた集合・パターン上の位置・ホールド」の状態で探索し、失敗状態をメモ化します。
3. **到達判定（reach.rs）**: solution-finder は目標位置から 1 マスずつ逆向きに再帰探索しますが、
   ここでは各回転ごとに「置ける位置」「到達できる位置」を列ごとの `u32` で持ち、
   左右移動・ソフトドロップ（Kogge-Stone 方式のフィル）・キック付き回転をシフト演算で一括に伝播させます。
   10 レーンの同じ演算なのでコンパイラが SIMD 化しやすい形です。
   まっすぐ落とせる位置はこの計算自体を省略します。

## 速度

同じマシン（4 コア）で、Java は `java -jar sfinder.jar`（JVM 起動を含む）、tetris-finger はリリースビルドで計測した壁時計時間です。

| ケース | solution-finder 1.43 | tetris-finger | 解の数 |
|---|---|---|---|
| tetrilab の実データ（4 段、`LJITZSTSJZ`、ホールドあり） | 1.88 s | 0.11 s | 418（一致） |
| 5 段、`SLZI,*p7`、ホールドなし | 2.80 s | 0.07 s | 202（一致） |
| 4 段、`OLZJIJLSJT`、ホールドあり | 3.19 s | 0.07 s | 481（一致） |
| tetrilab の盤面で `*p7,*p3` | 10 分で終わらず | 1.35 s | 48,559 |
| 空の 4 段、`*p7,*p4` | 10 分で終わらず | 19 s | 438,791 |

## 検証

`scripts/` に solution-finder（Java）との差分テストがあります。
CSV を元座標のミノ配置の集合に戻して比較し、各手順が合法（重なりなし・接地・
パターンからホールド込みで組める順）であることも確認します。

```bash
# 2 つの出力を解の集合として比較
python3 scripts/compare.py FIELD.txt sfinder_unique.csv tetris-finger_unique.csv --sequence LJITZSTSJZ
# ランダムな盤面・パターン・ホールド有無・ドロップ種別・キックで差分テスト
python3 scripts/fuzz.py path/to/sfinder.jar 150 42
```

## ライセンス

MIT。アルゴリズムの仕様・SRS テーブル・入出力形式は solution-finder（MIT, © knewjade）に基づきます。
