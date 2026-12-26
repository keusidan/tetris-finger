# tetris-finger

[solution-finder](https://github.com/knewjade/solution-finder)（knewjade 氏, MIT）を Rust で書き直したものです。
速度を最優先にしています。**コマンド名とオプションは solution-finder と互換**で、
`java -jar sfinder.jar <command> ...` を `tetris-finger <command> ...` に置き換えれば動きます。
`path` の既定の出力は solution-finder と同じ **HTML** です。`-f fumen` で 1 行 1 解のテト譜、`-f csv` で solution-finder 形式の CSV（`-k none/solution/pattern/use`）を出力できます。

| コマンド | 内容 | solution-finder との一致 |
|---|---|---|
| `path` | パターンから組めるパフェ手順をすべて列挙（既定は HTML、`-f fumen` でテト譜、`-f csv` で CSV。`-L 2` で minimal、`-r yes` で指定ミノの固定） | 解の集合が一致（fuzz テスト） |
| `percent` | 全ミノ順に対するパフェ成功率・ツリー・失敗パターン（既定はネクスト 5 個まで見える場合） | `-n all` で成功率・ツリー・失敗パターンの並びまで一致（8 ケース、`tests/compat`） |
| `setup` | fill / margin / free で指定したマスを埋める置き方を列挙 | 8 ケースで解の集合・手順数・「使用ミノ」の並びまで一致（`tests/compat`） |
| `cover` | 各テト譜を組めるミノ順の割合（モード・ミラー・ページ範囲） | ドキュメントの例と 80 以上の組み合わせで一致。11 ケースは標準出力・表まで `tests/compat` で確認 |
| `spin` | T スピンできる置き方（足場・屋根の探索込み） | ドキュメントの例で 201 件すべて一致 |
| `ren` (`combo`) | REN が続く置き方 | REN 数ごとの手順まで一致 |
| `nextbag` | 盤面から次の 1 巡（7 ミノ）の全 5040 順のうち T スピンを打てる順の数 | （独自） |
| `path --tst --tsd` | 2 巡目 TST → 3 巡目 TSD + 8 段 PC のテンプレの順位 | （独自） |
| `lut` | 4 ライン PC の表と盤面ファイル（`.tfb`）の作成・確認 | （独自） |
| `util seq` / `util fumen` | パターン展開・ホールド順 / テト譜の変換 | どちらも標準出力が**行単位で完全一致**（`tests/compat`、`util seq` は 20 ケース、`util fumen` は 9 ケース） |
| `util fig` | テト譜を GIF / PNG に変換（ネクスト・ホールド・テーマ・ページ範囲） | 全フレームの**ピクセルが一致**（21 ケース、`tests/compat`） |
| `verify kicks` | キックのテスト用テト譜 | 標準出力が完全一致（`srs`・`nokick90/180`・`@ファイル`） |

## 使い方

```bash
cargo build --release
./target/release/tetris-finger path -t v115@... -p 'LJITZSTSJZ' -o output/path
# => output/path_unique.html（solution-finder と同じ HTML）
./target/release/tetris-finger path -t v115@... -p 'LJITZSTSJZ' -f fumen -o output/path
# => output/path_unique.txt（1 行 1 解のテト譜）
./target/release/tetris-finger percent -t v115@... -p '*p7' -c 4          # ネクスト 5 個
./target/release/tetris-finger percent -t v115@... -p '*p7' -c 4 -n all   # 順番が全部わかっている場合（solution-finder と同じ）
./target/release/tetris-finger spin -t v115@zgD8FeE8EeF8DeG8CeH8LeAgH -p '*p7' -ft 4
./target/release/tetris-finger <command> --help   # オプション一覧
```

共通オプション:

| オプション | 説明 |
|---|---|
| `-t, --tetfu` / `-P, --page` | テト譜（v115）と読み込むページ。コメントの `#Q=` やオプションも読み取ります |
| `-fp, --field-path` | フィールドファイル（1 行目が消去ライン数、以降は上から下へ `_`=空き / それ以外=ブロック。テト譜も可） |
| `-p, --patterns` / `-pp, --patterns-path` | ミノ順パターン（`TIJLOSZ`, `*`, `*p7`, `*!`, `[SZ]`, `[^T]`, `[TIJ]p2` …） |
| `-H, --hold` | `use`（既定）/ `avoid` |
| `-d, --drop` | `softdrop`（既定）/ `harddrop` / `softdrop180` / `t-softdrop`（`cover` では `tsz`〜`tst` も） |
| `-K, --kicks` | `srs`（既定）/ `nokicks` / `srs+`（TETR.IO の SRS+）/ `tetrio-srs`（TETR.IO の SRS）/ `jstris180`（Jstris の 180 回転。実機未確認）/ `@ファイル`（`.properties` 形式）。180 回転を使うには `-d softdrop180` も指定 |
| `-o, --output-base` | 出力先（`-` で標準出力） |
| `-th, --threads` | スレッド数（0 以下で全コア） |
| `-lp, --log-path` | ログファイル |

### `percent -n, --next`（独自）

`percent` は、操作中のミノとネクスト 5 個だけが見えている前提で、最善に選んだときの成功率を出します。

| 値 | 意味 |
|---|---|
| `5`（既定） | ネクストが 5 個見える。`0` 以上の好きな数を指定できます |
| `all` | ミノ順が最後までわかっている。solution-finder と同じ計算で、出力も同じです |

* まだ見えていないミノは、パターンに合う順（重複なし）がどれも同じ確率で来るものとします。7 種 1 巡で残りが決まるミノは、見えていなくてもわかるものとして扱います
* ホールドが空のときにホールドすると、次のミノを置く前に、見えるミノが 1 個増えます
* ホールドは空から始まります。パターンの先頭にホールド済みのミノを書いた場合（`T,*p7` など）、最初の判断で見えるミノが実際より 1 個少なくなります
* 同じ成功率の選び方が複数あるときは 1 つに決めます。合計は変わりませんが、失敗パターンの一覧と、最初に見えるミノより深いツリーの値は選び方で変わることがあります
* 使うミノが 6 個以下なら最初に全部見えるので、`all` と同じ値になります

空の 4 段・`*p7,*p3`・ホールドありの成功率と時間（4 コア）:

| `-n` | 成功率 | 時間 | 最大メモリ |
|---|---|---|---|
| `5` | 97.31 % | 56 s | 3.2 GB |
| `all` | 100 % | 22 s | 1.1 GB |

### `percent -r, --rough`（独自）: 解の有無を大まかに振り分ける

空の 4 段からのパフェについて、解があるミノ順とないミノ順を短時間で 3 つに分けます。

| 分類 | 意味 |
|---|---|
| `solution` | 解が見つかった。必ずパフェできます |
| `undecided` | どちらとも決めていない |
| `no solution` | 必ずパフェできません |

* **取り逃しはありません**。解のないミノ順はすべて `undecided` か `no solution` に、解のあるミノ順はすべて `solution` か `undecided` に入ります
* 厳密に知りたいときは、`undecided` に残ったミノ順だけを `percent -n all` で調べます
* 使えるのは、空の 4 段・ホールドあり・SRS・ソフトドロップで、7 種 1 巡から続けて出るミノの組だけです。ミノ順は最後まで見えているものとします
* 11 ミノのパターンは「ホールド 1 個 + 続く 10 個」として読めます。`-fc -1` で一覧を全部出します

```bash
tetris-finger percent -t v115@vhAAgH -c 4 -p '*,*p5,*p5' --rough          # ホールド 1 個 + 巡の途中から 10 個
tetris-finger percent -t v115@vhAAgH -c 4 -p 'ZZOJLSOZJIS' --rough        # 1 つの順だけ
```

7 種 1 巡で起こりうる「ホールド 1 個 + 続く 10 個」全部（99,736,560 通り）では、4 コアで約 5 秒・最大 0.7 GB、
解あり 99.39 %・未決 0.55 %・解なし 0.06 % です。全部の埋め方を使って厳密に調べると、解のないミノ順は 62,834 通りでした
（`tests/fixtures/no_solution_orders.txt.gz`）。取り逃しがないことは、この一覧とテストで比べています。

* 解を探す側は、ミノの組ごとに 20 通りの埋め方だけを使い、各手で見込みの高い 100 盤面だけを残します。見つかった解は本物なので、「解あり」に間違いは入りません
* 解がないと言う側は、最初の 6 ミノの置いた順を忘れて、最後の 4 ミノの順と合うかだけを見ます。条件をゆるめているだけなので、「解なし」に解のある順は入りません
* 使うデータ（`src/rough.bin`、387 KB）は実行ファイルに入っています。作り直すには `tetris-finger lut rough --lut 4linepc.lut.gz -o src/rough.bin`（4 コアで約 4 分）

`path -f fumen` の出力 `<出力名>_unique.txt` は 1 行に 1 解のテト譜です。1 ページ目が初期盤面と最初のミノで、
以降 1 ページ 1 ミノずつ組み立て順に置かれ、ページ間でライン消去されます。
組み立て順は solution-finder と違い、**入力パターンのミノ順（ホールド込み）で実際に組める順**です。
プログラムで手順を読みたいときは `-f csv`（`-k none` は `ミノ,回転,x,y;...` を 1 行 1 解で出力）か、
`tetris-finger util fumen -M ops -fp <出力ファイル>` で変換してください。
`-f csv -k solution/pattern/use` は solution-finder と同じ見出し・列（`テト譜,使用ミノ,対応ツモ数 …` など）の CSV を 1 ファイルで出力します。
出力のテト譜は CI で [knewjade/tetris-fumen](https://github.com/knewjade/tetris-fumen) を使って
デコードし、各ミノが置けてパフェになることを確認しています（`scripts/verify_fumen.js`）。

### 4 ライン PC の LUT（ダウンロード）

[Releases](https://github.com/keusidan/tetris-finger/releases/latest) から `4linepc.lut.gz` をダウンロードできます。
空の 4 段盤面を 10 ミノで埋め、何らかの順で積める組（23,737,025 組）をすべて収録した表です。
実行ファイルと同じフォルダかカレントディレクトリに置くか `--lut 4linepc.lut.gz` を指定すると、
`path` と `percent` は空の 4 段盤面（SRS、ソフトドロップ / ハードドロップ）で埋め方の探索を省略します
（`--lut none` で無効）。結果は表なしの探索と同じです。

| ケース（空の 4 段） | 表なし | 表あり |
|---|---|---|
| `path -p '*p7,*p4'` | 21.5 s | 7.8 s |
| `percent -p 'L,*p7,*p2' -H avoid` | 17.3 s | 8.1 s |

自分で作る場合は `tetris-finger lut build -o 4linepc.lut.gz`（12 スレッドで約 4 分）。

### リリース

`main` に push すると GitHub Actions（`.github/workflows/release.yml`）が、テスト・各 OS のバイナリ作成・
LUT の作成（探索コードが変わったときだけ作り直し）・テト譜の検証を行い、Release を公開します。

### `spin` について

solution-finder の `spin` と同じ考え方（ライン埋め → 足場 → T → 屋根、各ミノが必要なことの確認）を
別のアルゴリズムで実装しています。

1. T の位置と T で消す行（`-c` 行以上）、T より先に消える行を決め、それらの空きマスと
   T スピンに必要な隅を完全被覆で埋めます（一番下の空きマスを覆うミノから選ぶので重複なし）。
2. 浮いているミノがあれば、その真下を支える足場ミノを最小数だけ追加します。
3. 他のミノを何らかの順で積めて、T が回転で入り 3 隅が埋まれば `O`。入れなければ屋根を探します。
   屋根は「それ以上減らせない組」をすべて列挙します（`-mr` で数を制限）。
4. T の消去に関わらないミノが、隅・支え・T の回転入れのどれかに必要かを確認し、不要なものを含む解は捨てます。

`-f strict`（既定）/ `ignore-t` / `none` で `O` / `X` / `-` の表示を絞り込めます。
FIN / NEO / ISO の判定も同じ規則（裏向きからの回転とキック番号）です。

### `nextbag` について

テト譜の最後のページ（ミノを置いてライン消去した後）から、次の 1 巡 7 ミノの 5040 通りの順それぞれで、
その巡の T で T スピン（既定は TSD、`-l` で消去行数、`-m yes` で Mini も可）を打てるかを数えます。
順はすべて分かっている前提で、ホールドあり（空から開始）、T 以外のミノは `-ht` 行（既定 6）より下に置き、
T より前のライン消去は `-cb`（既定 yes）で切り替えます。

```sh
tetris-finger nextbag -t v115@vhG5IJTbB/qB0pBGsBatBFmB      # => fumen  5040  5040
tetris-finger nextbag -i fumens.txt -K tetrio-srs -d softdrop180
```

- 探索は（盤面・ホールド・未出のミノ）をメモ化した深さ優先探索で、親がまだ必要な順だけを調べ、平らな盤面から試します。

### `path --tst --tsd` について（独自）

```sh
tetris-finger path '*p7*p7*p7' --tst --tsd          # => output/path_opener.html と標準出力
tetris-finger path '*p7*p7*p7' --tst --tsd -n 20 -f csv -o output/openers
```

空の盤面から 2 巡目の最後に TST、3 巡目に TSD と 8 段 PC をとるテンプレを、率の高い順に並べます。
`*` がシェルに展開されないように、パターンは引用符で囲んでください（`-p '*p7*p7*p7'` でも同じです）。

- **1 巡目の形ごと**: 6 ミノとホールド 1 つの形。率 = 1 巡目でその形になる順の割合 × 2 巡目の順ごとに一番よい分岐を選んだときの TSD+PC 率の平均。
  2 巡目の順は 1 巡目を置き終えたときに分かり、3 巡目の順は分からない前提です。
- **TST までの形ごと**: 14 ミノを固定した形（13 ミノ + 3 巡目へのホールド 1 つも含む）。率 = 2 巡分の全順 5040 × 5040 のうち組める割合 × TST 後の盤面の TSD+PC 率。
- どちらも「そのまま」「反転」「どちらか」（少なくとも片方の向きで組める順。両方で組めるときは率のよい向き）を出します。
- TST より前のライン消去と、消去で分かれるミノは含みません。

| オプション | 説明 |
|---|---|
| `-n, --count` | それぞれ何位まで出すか（既定 10） |
| `-f` | `html`（既定、分岐つき）/ `csv` / `fumen`（1 行 1 テト譜） |
| `-lu, --lut` | 内蔵の表の代わりに使う盤面ファイル（`.tfb`） |

対応しているのは SRS・ソフトドロップ・ホールドあり・8 段・3 巡だけです。

TST 後に残りうる 5 段の盤面のうち TSD+PC 率が 48 % 以上の 12,341 個を、完成形から 1 ミノずつ戻して先に数え、実行ファイルに内蔵しています
（`src/opener/boards.tfb`、79 KB）。戻す途中で率の低い盤面を捨てるため、この表に漏れがないことは証明していません。
漏れがあると、その盤面を使う形の率は実際より低く出ます。作り直すときは次のようにします（1 組に 4 コアで 5 分以内、メモリは最大 12 GB ほど）。

```sh
tetris-finger lut openers -o boards.tfb             # 全 8 組（ホールド 7 種と「なし」）
tetris-finger lut openers -g O -o O.tfb             # 1 組だけ
tetris-finger lut openers -m O.tfb T.tfb ... -o boards.tfb
tetris-finger lut info boards.tfb
```

### 盤面ファイル `.tfb`

盤面と、盤面ごとの数を保存する形式です（`src/boards.rs`、段数は 12 段まで）。

| 位置 | 内容 |
|---|---|
| 8 バイト | `TFBOARD` と形式の番号（1） |
| u32 と本文 | `名前=値` の行（回転法則など） |
| 残り | gzip。段数、数の列の名前、組ごとの盤面と数 |

- 盤面は下の段から順に並べ、前の盤面と同じ段は「何段同じか」だけを書きます。多くの盤面に共通する段は 1 回しか入らず、下の段を根にした木と同じ形になります。
- 段の下位 8 ビット・上位 2 ビット・数の各バイトは別々にまとめます。似た値が並ぶので gzip がよく効きます。
- 壊れたファイルは gzip の CRC-32 で見つけます。

### 実装していないもの・違い

* 未実装: `verify` は `verify kicks` のみ
* **`path -L`（出力レイヤー）は速度優先で省略しています。** solution-finder の既定は minimal も出力しますが、
  この実装の既定は unique のみです（`--max-layer 2` を明示したときだけ `*_minimal.txt` を出力）。
  `--max-layer 2` の既定（`-so yes`）は solution-finder と 5 fixture で一致を確認。
  `-so no`（ホールド展開したミノ順での集計）は実装済みで、5 fixture で minimal の数・unique の割合が一致します。
  `-f html` は solution-finder と同じ節（`NotDeletedLine` / `DeletedLine`）・ソート規則・割合で出力します（独自の書式）。
  **差が残る点**: 同じ性能の解が複数あるとき minimal にどれが残るかは solution-finder の探索順に依存し、一致しない場合があります
  （件数・割合は一致。例: `sequence_481` の単一解 minimal は「消えるライン」の分類が変わる）
* `path --reserved yes` は solution-finder と 6 ケースで一致を確認
* `cover -sb`（初期 B2B）・`-P yes`（優先度）は solution-finder と 14 ケースで一致を確認
* `verify kicks` は solution-finder の出力（特権スピンの印 ` @`、ロック指定を含む）と 56 テト譜で同一にデコードされることを確認
* `setup` は `--n-pieces` の補助ミノ（余白だけに置くミノ）の規則と `--exclude`（`free` は元座標、`strict-holes` は
  下・横だけの塗りつぶし）を solution-finder のソースに合わせ、11 ケースで一致を確認（以前の 20 / 14 の差は解消）
* `ren` は solution-finder と同じ探索に合わせました。ミノごとに「盤面とホールド」が同じ状態は 1 つにまとめ、
  続けられなくなった状態と最後のミノまで消せた状態をすべて列挙し、REN 数ごとに分けて出力します。
  同じ状態に至る手順のうち載るのは最初に見つかったものですが、solution-finder は置き場所を `HashSet`
  （キーは `(24x + y) * 4 + 回転`）に入れて列挙し、状態も盤面とホールドの順に取り出すため、その列挙順も
  再現しています。ドキュメントの例（17 件）と、ランダムな地形・ミノ順 160 ケース
  （`-H avoid`・`-d harddrop` を含む。解があったのは 105 ケース）で、REN 数ごとの**手順（ミノと回転の並び）まで
  完全に一致**しました（`-d harddrop` の回転の列挙順だけは Java が `HashSet<Rotate>` の順なので、再現できているかは
  このケースで一致したことしか確認していません）。以前はこの実装は最大 REN の手順だけを全部列挙していたため、出力が変わりました
* **`ren` の独自オプション（solution-finder にはありません）**
  * `--routes N|all`（`-rt`、既定 `1`）: 同じ「盤面とホールド」に至る手順を、状態ごとに最大 N 件（`all` で全部）まで残します。
    既定の `1` は solution-finder と同じ（最初に見つかった 1 件）です。以前の `-ms/--max-solutions`（出力総数の上限）は**削除**し、
    この `--routes` に統合しました（総数の上限は持ちません）
  * `--order default|java|sorted`（`-or`）: `default`（= `java`）は solution-finder と同じ並び、`sorted` は各 REN 数の中をミノ名・回転順に並べ替えます
* `spin`: 4 段の V 字フィールド 5 種（`*p7`、`-ft 4`）と、ミノを `T,I,L,J,S` に絞って `-c 1` にした 1 ケースを、
  solution-finder（Java）の実行結果と比較しました。既定（1712 / 850 / 204 / 1561 / 3444 件）、`-r no`、`-mr 0`、`-mr 1`、
  `-fb 1`、`-fb 2`、`-c 1` で**解の集合が完全に一致**しました（途中のライン消去で分かれるミノ
  〈separable〉を含みます）。solution-finder に合わせた点: `-mr` は使用ミノの総数（T・埋めるミノ・足場を含む）で数える、
  屋根は壁の段階で空けたままにした T の角を使えない、T の角が 3 つ揃っているときは壁ミノを足さない、
  必要性の確認は屋根探索ありのときだけ行う（分かれたミノは、その行が消える前提のミノなので、
  行を作るミノを外した状態は「必要」とみなす）、屋根・足場が T の行以外の行を完成させる解は出さない。
* `spin -f none` も 4 段 V 字 5 種のうち 4 種（v1・v4・v5 と `T,I,L,J,S` の `-c 1`）で完全に一致しました。
  以前の余分な `-`（積めない）解は、solution-finder の足場の判定に合わせて消えました。判定は次のとおりです:
  ミノが「地面の上にある」とは、元の地形に乗っているか、その下で 1 ミノだけで揃う行（すぐ消える行）を除いた
  ほかのミノに乗っていること（T も同じ）。壁ミノは足場の段階より後に足されるため、埋めるミノを支えるのが
  壁の分離ミノだけで、その壁ミノが必要とする消去行を埋めるミノ自身が揃える場合は成立しない
  （足場の探索でも、足場ミノが必要とする消去行を支えられるミノが使う行に含めない）
* **`spin` の独自オプションと並び順**
  * `--max-solutions N|all`（`-ms`、既定 `all`）: 出力する解の数を、並べ替えた後の先頭 N 件に絞ります（ログに「X of Y」を出します）
  * `--order default|priority|sorted`（`-or`）: `default` は探索順、`priority` は solution-finder の解の優先度
    （MINI でない → ホールが少ない → T が低い → T 以外で消すラインが少ない → ミノ数が少ない）の昇順、`sorted` はミノ名順です。
    `priority` の順序は、solution-finder の CSV で 4 ケース（既定・`T,I,L,J,S` の `-c 1`・`-r no`・別地形）の優先度の並びが完全に一致することを確認しました
  * `--mirror-check`（`-mc`、`-fo csv` 専用）: 1 回の探索で、盤面と、その左右反転（ミノも反転）の両方の解を求めます。
    CSV の末尾に `side` 列を足し、`both`（両方で成立）/ `field`（元の盤面だけ）/ `mirror`（反転した盤面だけ）を書きます。
    座標はどの行も元の盤面のものです。SRS の I のキックは左右で試す順が違うため、両者の解は完全には一致しません。
    積む順だけが違う解は `field` と `mirror` の 2 行に分かれます。T のキックが左右対称でないキックファイルでは使えません
  * HTML の見出しと並びは solution-finder と同じ規則にしました（`Double [Regular]` / `[FIN]` / `[ISO]` / `[NEO]` / `[MINI]`、
    消去ライン数・形の優先度の降順）。以前は ISO と NEO の判定が solution-finder と違っていたため（例: ISO 30 件 vs 8 件、NEO が MINI 表示）、これを直しました。
    見出しの名前と件数が Java と一致することを 4 ケースで、節の中の並び（`-or priority`）も同じ 4 ケースで確認しました
  * `hole` は solution-finder の数え方（ブロックの真下にある空きマス）に合わせました
  * **未対応（差が残る点）**: `-fo csv` の列・列名（Java は日本語見出し・`名前` 列が Regular で空欄・回転の表記違い）は solution-finder と同じではありません。
    CSV の並びは `--order` に従います（Java は優先度順）
  * `--csv-java`（`-cj`）: solution-finder 形式の CSV（日本語見出し・`roof` 列なし・回転 `0/L/2/R`・`t-deleted-linekey`・Regular は名前が空欄・テト譜は 1 ページで
    コメントにミノ名）を出力し、並びは既定で優先度順です。**未完成**: ヘッダ・各列の値の分布（`-r no` を含む 4 ケース）は Java と一致しましたが、
    「使用ミノ」の並び（Java は T 先頭で発見順、こちらは T 末尾）が違うため、テト譜のコメントも一致しません。`c1`（`-c 1`）では名前の列も 1 件分布が違います。
    `t-deleted-linekey` は常に 0、`-s yes` との併用は未検証です
* `percent`: solution-finder は失敗パターンを `HashSet<LongPieces>` の走査順で出すため、その順（ハッシュの上位ビットの折り畳み・
  テーブルサイズ・挿入順）を再現しています（パターンの列挙が 600 万を超えるときは再現せず、従来の辞書順）。
  ツリーの `*` 行（根の子が 2 つ以上のときだけ）、`-td` の上限（パターンのミノ数）、`-fc 0` / `-fc -1`、`nothing`、
  ミノ数が多すぎるときの警告ブロックも合わせました（いずれも `-n all` のとき。既定のネクスト 5 個は独自の計算で、設定に `Next: 5` の行が増えます）。JVM のロケールが UTF-8 でないと `∟` は `?` で出ます（比較では同一視）
* `util seq` は solution-finder の `CountReverse/ForwardOrderLookUp`・`limit`・方程式の解釈を移植し、列挙順（`PermutationIterable`）も
  合わせました。差が残る点: `[...]`（括弧）の中の並びは Java が `HashSet<Piece>` の順（実行ごとに保証されない）のため、Rust はミノ名順です
  （出力される**集合**は一致）。`util seq` のエラー時の終了コードは Java が 0、こちらは 1 です
* `util fumen` は `?` の折り返し（Java は 47 文字ごと、末尾が区切りに当たるときも `?` を付ける）、コメントのエスケープ（空白を `%20` にしない）、
  `filter` の高さの変換（ライン消去の鍵 `OperationTransform` の方式）とページごとのコメントを合わせ、出力が**1 文字単位で一致**します
* `util fig` は solution-finder の描画（平らなブロック・`theme/<名前>.properties`・`#Q=` のネクスト/ホールド枠・`-f basic/right/no`・`-n`・`-l`・`-s/-e`・`-d`・`-L`・`-F gif/png`）を
  移植し、PNG・GIF とも全ページのピクセルが一致します（Java 出力との比較は `tests/compat`、GIF は遅延・ループ指定まで）。
  エンコーダは `gif` / `png` クレートです。テーマ（`default` / `four` / `fumen` / `mipi`）は実行ファイルに内蔵し、
  作業ディレクトリに `theme/<名前>.properties` があればそちらを優先します（solution-finder と同じ置き場）。
  **差が残る点**: `-l` が 24 を超えると Java は配列外参照で異常終了しますが、こちらは空行として描画します。
  PNG の出力先ディレクトリ名（`yyyyMMdd_HHmmss`）は UTC です（Java は JVM のタイムゾーン）。`-o` に親ディレクトリがないとき（`-o fig.png`）、
  Java は例外になりますがこちらはカレントディレクトリに出力します。GIF の圧縮バイト列は同一ではありません（デコード結果が同一）
  **独自の見た目**（solution-finder にはなく、ピクセル比較の対象外）: `-S, --style flat|shadow`（既定は `sfinder` = 上記の描画）。
  `flat` は盤面だけの画像（10 列、ブロックの上辺に明るい帯、薄い背景。タイルは既定 22px）、`shadow` は半透明の影・1 タイルの余白・
  ライン消去中の行の別色つき（タイルは既定 20px、`-pl, --palette light|dark`）です。共通で `-ts, --tile-size`（px）、`-tr, --transparent yes`（背景を透明に。
  PNG は RGBA、GIF は透明色つき）、`-l`（行数）、`-s/-e/-d/-L/-F` が使えます。この 2 つの見た目では `-n` / `-H` / `-f` / `-c`（ネクスト・ホールド・枠・テーマ）は使いません。
  **ページのコメントは描画しません**（フォント描画を持たないため省略）。テストは `tests/fig_styles.rs`（画像サイズ・各マスの中心色・影・透明・GIF の透明色、5 ケース）
* `path -f csv`: 4 つのキー（`none` / `solution` / `pattern` / `use`）を solution-finder と 5 つの地形で比較し、行の集合が一致することを確認しました
  （`tests/compat` の `pathcsv_*` 11 ケース）。**差が残る点**: `-k none` の minimal は同じ性能の解のうちどれを残すかが違うことがあります。
  `solution` / `pattern` / `use` は `-L` を無視します。`-o -`（標準出力）ではログが CSV に混ざります。行の並びは Java の並列出力の順ではありません
* `setup` の「使用ミノ」は solution-finder の並び（pack 探索の列挙順、`--n-pieces` の補助ミノがあるときは局所探索で最初に積める順）を
  再現しており、`-fo csv` の 8 ケース・計 131 行すべて名前まで一致します。**未検証**: 高さ 5 以上の地形（Java は幅 2 のブロック）と、
  同じミノを複数使うパターンでの並び
* `spin` の比較は solution-finder の出力をフィールドの形（テト譜をデコードした結果）で集合にして行っています。
  ミノの並び順や解の並びは比較していません。上記のほか、ランダムな地形・ミノ・オプション 22 ケース（`-c 1`・`-fb 1`・`-f none` を含む）でも一致しました。それ以外のフィールド・パターンは未検証です

## しくみ

```
src/
  piece.rs    ミノ・回転・形状。同じブロックを占める回転の同一視（solution-finder の MinoShifter 相当）
  kicks.rs    回転法則。SRS はオフセット表から導出。TETR.IO の SRS / SRS+（180 回転キック付き）も内蔵、.properties のキック定義も読み込み可
  field.rs    盤面。行優先 u128（探索用、元座標）と列優先 [u32; 10]（移動判定用、ライン消去後）
  pattern.rs  ミノ順パターン。列挙せずに小さなオートマトンとして辿る（*p7*p7 でもメモリ不要）
  reach.rs    到達判定。ビットボードの塗りつぶし（後述）
  pack.rs     空きマスを埋めるミノ集合の列挙（完全被覆）
  buildup.rs  ミノ集合を、パターンのミノ順とホールドで実際に積めるかの判定
  path.rs     path コマンド本体（rayon で並列化）
  pcexist.rs  1 つの盤面で、残りミノの組ごとにパフェがあるかをまとめて判定（ライブラリのみ。ミノ順は問わない）
  percent.rs  percent: 組める手の和集合グラフ（StackGraph）とミノ順オートマトンの積をメモ化して評価
  rough.rs    percent --rough: 解の有無の大まかな振り分け
  preview.rs  percent: 見えるネクストの数を限った成功率（同じに見えるミノ順ごとに最善の手を選ぶ）
  cover.rs    cover: テト譜の配置を元座標のミノ集合に戻し、percent と同じ評価器を使う
  setup.rs    setup: fill マスの完全被覆 + 積める順の数え上げ
  spin.rs     spin: T 位置ごとの完全被覆 → 足場 → 屋根 → 必要性の確認
  ren.rs      ren: ミノごとに「盤面とホールド」が同じ状態をまとめる幅優先探索
  fumen.rs    テト譜（v115）のエンコード・デコード
  lut.rs      空盤面のパフェ組の表（LUT）の作成・読み込み
  app/        コマンドライン（オプション解析・出力）
```

1. **ミノ集合の列挙（pack.rs）**: 「一番下・左の空きマスを覆うミノ」を順に選ぶ完全被覆探索。
   途中のラインが先に消える前提で行をまたぐミノ（solution-finder の separable mino）も扱います。
   ライン消去の順序が循環して成立しない組は、2 つ目の該当ミノを置いた時点で枝刈りします。
   ミノを置くたびに、そのミノに接する空きマスがまだ何かのミノで覆えるかを確認し、覆えないなら枝刈りします
   （行き止まりの大半は「一番下の空きマスを覆えるミノがない」状態でした）。
   パターンで使えるミノかどうかの判定は、同じ節点ではミノの種類ごとに 1 回だけ行います。
2. **組み立て判定（buildup.rs）**: まず「ミノ順を無視すればどこかの順で積めるか」を
   部分集合ごとにメモ化して判定し、積めない集合（大半）を早期に捨てます。
   次に「置いた集合・パターン上の位置・ホールド」の状態で探索し、失敗状態をメモ化します。
   この 2 つのメモはミノ順によらないので、同じ集合への続けての問い合わせ（`setup` の積める順の数え上げ、
   `path` の HTML / CSV 用の集計）では作り直さずに使い回します。
3. **到達判定（reach.rs）**: solution-finder は目標位置から 1 マスずつ逆向きに再帰探索しますが、
   ここでは各回転ごとに「置ける位置」「到達できる位置」を列ごとの `u32` で持ち、
   左右移動・ソフトドロップ（Kogge-Stone 方式のフィル）・キック付き回転をシフト演算で一括に伝播させます。
   10 レーンの同じ演算なのでコンパイラが SIMD 化しやすい形です。
   まっすぐ落とせる位置はこの計算自体を省略します。
   計算した到達範囲は「見えている盤面とミノ」をキーにスレッドごとに保存し（最大 65,536 件）、
   別の候補で同じ盤面が出てきたときに使い回します。
4. **HTML の割合（path）**: 各解が何通りのツモ順で組めるかは、解ごとに 1 つのメモ表でまとめて数えます。
   minimal（`-L 2`）を出さないときは集合を保持せず件数だけを残します。

## 速度

同じマシン（4 コア）で、Java は `java -jar sfinder.jar`（JVM 起動を含む）、tetris-finger はリリースビルドで計測した壁時計時間です。

| コマンド / ケース | solution-finder 1.43 | tetris-finger | 結果 |
|---|---|---|---|
| path: tetrilab の実データ（4 段、`LJITZSTSJZ`） | 1.88 s | 0.11 s | 418 件（一致） |
| path: 5 段、`SLZI,*p7`、ホールドなし | 2.80 s | 0.07 s | 202 件（一致） |
| path: tetrilab の盤面で `*p7,*p3` | 10 分で終わらず | 1.35 s | 48,559 件 |
| path: 空の 4 段、`*p7,*p4` | 10 分で終わらず | 19 s | 438,791 件 |
| percent: fuzz の 1 ケース | 5.8 s | 0.006 s | 一致 |
| cover: ドキュメントの例 | 約 0.2 s | 約 0.004 s | 一致 |
| setup: ドキュメントの例 | 0.2〜0.8 s | 0.004〜0.009 s | 一致 |
| spin: ドキュメントの例（`-ft 4`） | 0.41 s | 0.017 s | 201 件（一致） |
| spin: 4 段の V 字地形、`*p7` | 3.0 s | 0.3 s | 1712 件（一致） |

### パリティについて

市松模様のパリティは、途中のライン消去で分かれるミノ（separable）があると色が変わるため使えません
（実際にテストケースで解が欠けました）。代わりに**列パリティ**（偶数列と奇数列のブロック数の差。
L/J と縦 T は ±2、縦 I は ±4）を `pack.rs` の枝刈りに入れています。
効果は盤面しだいで、tetrilab の盤面の `path *p7,*p3`（CSV）では外したほうが約 1 割速く、
空の 4 段の `path *p7,*p3` では入れたほうが約 2 割速い結果でした（1 回の計測）。
`setup` では使っていません。`setup` の時間の大半は積める順の数え上げと到達判定で、
被覆探索そのものは 1% 未満（callgrind）だったためです。

### 高速化の効果（同じマシン、4 スレッド、出力は変更前と同一）

| ケース | 変更前 | 変更後 |
|---|---|---|
| path: tetrilab の盤面で `*p7,*p3`（CSV） | 5.3 s | 4.1 s |
| path: tetrilab の盤面で `*p7,*p3`（HTML、既定） | 44 s・最大 6.2 GB | 11 s・最大 0.33 GB |
| path: 空の 4 段、`*p7,*p3`（CSV） | 39 s | 29 s |
| percent: tetrilab の盤面で `*p7,*p3` | 10.9 s | 8.9 s |
| setup: 4 段（fill 24 マス・margin 12 マス）、`*p7,*p3 -c yes` | 10.6 s | 7.0 s |
| setup: 5 段（fill 32 マス・margin 18 マス）、`*p7,*p2` | 29 s | 19 s |
| percent: 空の 4 段、`*p7,*p3` | 49 s・最大 3.5 GB | 47 s・最大 1.0 GB |
| percent: 空の 4 段、`S,Z,T,*p4,*p3` | メモリ不足で停止（10 GB 超） | 175 s・最大 1.8 GB |

## 検証

### solution-finder との互換テスト（`cargo test --release --test compat`）

`tests/compat/<ケース>/` に solution-finder（Java）の**実際の出力**（`expected*`）とコマンドライン（`args`）を置き、
`tests/compat.rs` が同じ引数でこの実装を実行して正規化したうえで比較します
（解は集合として、節の見出しと件数、順序が仕様にあるものは順序まで）。ケースは `scripts/make_golden.py` で作り直せます:

```bash
SFINDER="java -jar sfinder.jar" python3 scripts/make_golden.py            # 全ケース
SFINDER="java -jar sfinder.jar" python3 scripts/make_golden.py spin_ seq_ # 接頭辞で絞る
```

現在のケース: `spin`（CSV・`--csv-java`・HTML の節を 15 ケース）、`ren`（12）、`path`（HTML・unique/minimal を `-so yes/no` の 10 ケース）、
`percent`（8）、`setup`（8）、`path` の CSV（`pathcsv`、11 ケース）、`cover`（11）、`util seq`（20）、`util fumen`（9）、`util fig`（21: PNG 17・GIF 4。独自スタイルは `tests/fig_styles.rs` の 5 ケース）、`verify kicks`（5）。

### 既知値テスト（Java 不要）

`tests/percent_known.rs` は、Java を実行せずに `percent` の成功率を既知の値と比べます。

* パフェテンプレ 14 ケース（solution-finder 0.502 で公表された値）: 全体の成功率と最初のミノ別の成功率が一致すること
* 空の盤面からの 1 回目のパフェ（`*p7,*p3`、4 段）: ホールドありで 100%、ホールドなしで 97.27%（後者はこの実装の値を回帰値として固定）。
  どちらも `-n all` の値です。ネクスト 5 個では 97.31%（この実装の値）。リリースビルドで 2 分ほどかかるため `#[ignore]` にしています

```bash
cargo test --test percent_known                                # テンプレ 14 ケース
cargo test --release --test percent_known -- --ignored        # 1 回目のパフェ
```

### 差分テスト（ランダム）

`scripts/` に solution-finder（Java）との差分テストがあります。
出力（solution-finder の CSV / tetris-finger のテト譜）を元座標のミノ配置の集合に戻して比較し、各手順が合法（重なりなし・接地・
パターンからホールド込みで組める順）であることも確認します。

```bash
# 2 つの出力を解の集合として比較
python3 scripts/compare.py FIELD.txt sfinder_unique.csv tetris-finger_unique.txt --sequence LJITZSTSJZ
# ランダムな盤面・パターン・ホールド有無・ドロップ種別・キックで差分テスト
python3 scripts/fuzz.py path/to/sfinder.jar 150 42
# percent の差分テスト
python3 scripts/fuzz_percent.py path/to/sfinder.jar 20 1
```

## ライセンス

MIT。アルゴリズムの仕様・SRS テーブル・入出力形式は solution-finder（MIT, © knewjade）に基づきます。
