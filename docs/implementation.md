# 処理系の実装メモ（M0）

## 方針

- 実装言語は **Rust**。処理系そのものを `wasm32-wasip1` にビルドでき、
  サーバー（WASI）でも Service Worker でも同じバイナリを動かす構想に直結する
- M0 は**木を辿るインタプリタ**。型検査・マクロ・Wasm へのコンパイルはこの後

```
src/
  lexer.rs     字句解析（末尾 ? / ! 付き識別子、JS の手癖の検出）
  parser.rs    再帰下降パーサー（全部が式）
  ast.rs       構文木
  interp.rs    評価器（多重ディスパッチ、メソッド結合、末尾呼び出し）
  builtins.rs  prelude（組み込みの型と総称関数）
  value.rs     値と型
  diag.rs      constable の診断と `conspire interrogate`
```

## M0 で動くもの

| 機能 | メモ |
|---|---|
| 全部が式 | `if` 式、ブロックの値、`else` なしの `if` は `void` |
| `?` / `!` 付き識別子 | `eq?`、`setName!`。前に付く `!` は否定 |
| `let` / `let!` / シャドーイング | `let` への再代入は C0009 |
| 型注釈 | `let h: string \| void = ...` は**実行時**に確かめる |
| `record` | 継承（`record Piyo : Bird`）、レコードリテラル、`with` 式、アクセサの自動生成 |
| `generic` / `method` | 型注釈がディスパッチ条件。多重ディスパッチ、`Type[Piyo]`、`void`、`_` |
| メソッド結合 | `:before` / `:after` / `:around`、`callNextMethod`（corpse の先取り） |
| UFCS | `x.f(a)` → `f(x, a)`、`x.f` → `f(x)`（統一アクセス原則） |
| `Piyo.new()` | `new` は普通の総称関数。既定ではフィールドを順に受け取る |
| `is` | `is void`、`is string s`、`is Piyo { name, size: s }`、`is [x, ...rest]`、`&&` でつなげる |
| 数値塔 | Integer（多倍長）⊂ Rational ⊂ Number、Float。`1 / 3 + 1 / 6` → `1/2` |
| 厳格な真偽値 | `if` / `while` / `&&` / `\|\|` / `!` は Boolean だけ（C0010） |
| 末尾呼び出し最適化 | トランポリン。総称関数をまたいだ相互再帰も可 |
| constable | `var`、`==`、`!=`、`new X()`、`? :`、`typeof`、`null`、`this`、`??`、`class` を案内 |
| interrogate | `.WHAT` / `.WHO` / `.WHERE` / `.HOW`（総称関数のメソッド一覧） |

## 構想メモとの違い・決めたこと

- **型検査は実行時**：`hoge.length`（hoge が void かもしれない）はまだ実行時エラー。静的検査は M1 以降
- **JS の手癖はエラー**：構想メモでは `var` が `warning:` だったが、M0 では実行を止める
- **`eq?` は不変な値を値で比べる**：文字列も値で比べる（`eq?('a', 'a')` は true）。
  `eqv?` は M0 では `eq?` と同じ。`eq?(1, 1.0)` は false（型まで見る）
- **`!=` は使えない**：`!equal?(a, b)` と書く
- **`const` は `let` の別名**：構想メモの例にあるため
- **corpse / interrogate の一部は import なしで使える**：`import corpse;` は今は何もしない
- **`generic f(x) pure;` は読むだけ**：効果推論はまだない
- `@alibi(...)` などの注釈は読み飛ばす
- **`generic f(x);` は見えている総称関数を再利用する**：組み込みの `length` などを隠さない

### 変数と関数の名前空間（Lisp-2 の折衷案）

変数と関数を別の名前空間に置く（2026-12-14 決定）。素直な Lisp-2 にすると
`funcall` や `#'` に当たるものが要って JS っぽい見た目では小石になるので、折衷案にした。

| 名前空間 | 入るもの |
|---|---|
| 変数 | `let` / `let!`、引数、`is` や `for` の束縛、型の名前（`Piyo`）、`console` |
| 関数 | `function`、`generic`、`method`、レコードのアクセサ |

- **`x.f(a)` は関数の名前空間だけを見る**。`let name = p.name;` のあとでも `p.name` はアクセサを呼ぶ
- **裸の名前（`f(x)`、`map(f)`）は、スコープごとに変数を先に、なければ関数を見る**。
  `xs.filter(even?)` のように関数を値として渡すのはそのまま書ける
- `let f = x => ...;` で作ったラムダは `y.f()` と呼べない。`f(y)` と書く
  （`.` で呼べるのは宣言した関数だけ）
- `method` / `generic` / アクセサの定義は関数の名前空間だけを見るので、同じ名前の変数とはぶつからない
- `function` を総称関数にしたり、総称関数を `function` で置き換えたりはできない（エラー）
- 関数には代入できない

## 既知の制限（M0）

- **メモリリーク**：関数の中で関数を定義すると、環境とクロージャが循環参照して解放されない。
  常駐用途（dossier）の前に GC かアリーナかを決める
- **深い非末尾再帰**：診断なしでスタックオーバーフローにより異常終了する

## 次の段階の候補

1. 静的検査（`T | void` の扱い、`is` による絞り込み、constable を実行前に）
2. マクロ（`macro_rules!` 方式。試金石は corpse の `class`）
3. 文字列処理の標準ライブラリ（dossier M0 の準備）
4. Wasm へのコンパイル（WasmGC + 末尾呼び出し）
