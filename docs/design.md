# ConspireScript

> JS 嫌いの人のための、JS よりちょっと良い言語。
> JS には一切触れずに、JS っぽく書けます。

**Q. JavaScript とどういう関係ですか？**
A. 知らない人です。

---

## 名前の由来

- **cons**（Lisp のペア）+ **conspire**（共謀する）
- JS と Scheme が裏で手を組んだ言語
- 出発点：JS は元々「ブラウザで Scheme」になるはずだったのに、Java っぽい見た目を着せられた。その服の縫い目が、JS の「小石」の正体

## コンセプト

- **見た目は JS、中身は Scheme、実行は Wasm**
- JS の「何でもなさそうなところでつまずく小石」を片付ける
- 苦手な領域（ドラッグ操作・ゲームなど）は最初から担当外にして、他のプロダクトに任せる
- 狙う領域：業務アプリや管理画面を、小石なしで書く

---

## 言語仕様（構想）

### 全部が式

`if` もブロックも値を返す。三項演算子 `? :` は不要なので**廃止**。

```js
const label = if eq?(foo, bar) { 'ぴよ！' } else { 'ぴよ…' };
```

### `?` 付きの述語

`?` が空くので、Scheme の述語文化をそのまま持ち込める。

```js
if eq?(foo, bar) {
    console.log('ぴよ！');
}
```

- `eq?` / `eqv?` / `equal?` の3段階で比較する
- `==` は**存在しない**
- `null?`、`empty?`、`even?`、`void?` など

### `else` のない `if` と `void`

- `else` のない `if` の型は `T | void` になる（推論で自動的に付く）
- `void` は「ちゃんと存在する、ただ一つの値」（Rust の `()` に近い）
- `undefined` と `null` は統合・廃止

```js
let hoge : String | void = if eq?(a, b) { 'ほげ' };

console.log(hoge.length);
// コンパイルエラー: hoge は void かもしれない
```

### `is` によるパターンマッチ（C# 風）

```js
if hoge is void {
  console.log('なかった');
} else {
  console.log(hoge.length);  // ここでは String
}

if hoge is String s {
  console.log(s.length);
}
```

役割分担：

| 書き方 | 用途 | 例 |
|---|---|---|
| `is` | 型やパターンで判定する | `is void`、`is String s`、`is [x, ...rest]` |
| `?` 付きの述語 | 値の性質で判定する | `empty?(list)`、`even?(n)` |

`instanceof` と `typeof` は廃止。

### 数値塔

`Number` 一つではなく、Scheme / Smalltalk 風に区別する。

- Integer / SmallInteger / Rational など
- 整数は必要に応じて自動で BigInt 相当に昇格する
- 分数は Rational のまま保持する

```js
fact(30);        // 正確な整数値
1 / 3 + 1 / 6;   // => 1/2
```

### その他

- 末尾呼び出し最適化は**必須**（ループを再帰で書いてもよい）
- 衛生的マクロで構文を拡張できる（いちばん「共謀」っぽい機能）

---

## オブジェクトモデル

### 方針：プロトタイプでもクラスでもない

- **プロトタイプは採らない**：`this` のずれなど小石の産地。形が実行時に変わるので WasmGC の struct とも相性が悪い
- **クラスも中核には入れない**：継承を入れると Scheme らしさが薄れる
- **中核はレコード＋総称関数**
  - データは不変のレコード（Scheme の `define-record-type`、C# の `record`）
  - 振る舞いはデータの外に置いた総称関数で、型ごとにディスパッチ
  - `is` でそのまま分解できる
  - `this` が存在しないので小石が一つ消える

```js
record Piyo { name: String, size: Integer }

generic describe(x);

method describe(p: Piyo) {
  'ぴよ: ' + p.name
}

if x is Piyo { name, size } { ... }
```

### メソッド定義の記法

レシーバー専用の記法（`method Piyo(self) :: speak()` や `Piyo::speak`）は作らない。
**型注釈がそのままディスパッチの条件になる**（Julia・Dylan と同じ形）。

```js
method speak(self: Piyo) { 'ぴよ！' }

// 多重ディスパッチも同じ書き方
method collide(a: Piyo, b: Wall) { 'ぴよっ' }
```

### `:` と `is` の役割分担

| 記号 | 意味 | 使う場所 |
|---|---|---|
| `:` | **宣言**：「この型だよ」 | 変数の型注釈、`method` の引数（ディスパッチ条件） |
| `is` | **問い**：「この型かな？」 | `if` の中のパターンマッチ |

```js
let hoge: String = 'ほげ';
method collide(a: Piyo, b: Wall) { ... }
if x is Piyo p { ... }
```

### corpse：OOP サポートライブラリ

> ConspireScript の中核はレコードと総称関数です。
> どうしてもクラスが必要なら、corpse を使ってください。

- 名前は CLOS（クロス）がなまって corpse（コープス）。陰謀のあとには死体が出る
- Scheme の伝統（Guile の GOOPS、CHICKEN の COOPS、Tiny CLOS）に沿って、OOP は**言語の中核ではなくライブラリ**
- 中身は**なんちゃって CLOS**

**入れるもの**

- 多重ディスパッチ
- `before` / `after` / `around`（ログや権限チェックに便利で、業務アプリ向き）
- `call-next-method`

```js
method collide(a: Piyo, b: Wall) { 'ぴよっ' }

method collide :before (a: Piyo, b: _) {
  console.log('ぶつかる…');
}
```

**入れないもの**

- メタオブジェクトプロトコル（MOP）：沼なので本家に任せる
- 多重継承：入れても mixin 程度まで

**JS のクラス構文に似せる**：C# や JS から来た人が安心できるように、見た目は JS の `class` に寄せる。
ただし言語に組み込む「マジック」にはせず、**マクロで中核の構文に展開する**。

```js
import corpse;

// これが
class Piyo extends Bird {
  name: String;
  speak() { 'ぴよ！' }
}

// こう展開される
record Piyo : Bird { name: String }
method speak(self: Piyo) { 'ぴよ！' }
```

- corpse の `class` も中身はレコード＋総称関数なので、どちらで書いたコードも `is` で分解できる
- `before` / `after` / `around` は「実際に何が走るか」が見えにくくなるので、**呼び出しで走るメソッドを順番に表示するデバッグ用コマンド**を最初から付ける（陰謀の全貌を暴くツール）

---

## 呼び出し：UFCS

`x.f(a)` は `f(x, a)` の糖衣構文（D 言語・Nim の UFCS、C# の拡張メソッドに近い）。

```js
let piyo = Piyo.new('ぴよ');

piyo.speak();                     // speak(piyo) と同じ
piyo.feed('メロンパン').speak();  // チェーンもできる
speak(piyo);                      // 普通に呼んでもいい
```

- `piyo.` と打つと「第1引数に Piyo を受け取れる `method` の一覧」を補完に出せるので、総称関数の補完問題がほぼ解決する
- **ドットはただの書き換え**：`a.collide(b)` と書いても、ディスパッチは `a` と `b` の両方の型で決まる

### 変数と関数の名前空間（Lisp-2 の折衷案）

変数と関数は別の名前空間に置く（2026-12-14 決定。詳細は [処理系の実装メモ](implementation.md)）。

- `let`・引数・パターンの束縛・型の名前は**変数**、`function` / `generic` / `method`・アクセサは**関数**
- **`x.f(a)` は関数の名前空間だけを見る**。なので `x.f(a)` と `f(x, a)` が同じになるのは、`f` が宣言した関数のとき
- **裸の名前（`f(x)`、`map(f)`）は、変数を先に、なければ関数を見る**。`xs.filter(even?)` はそのまま書ける
- `let f = x => ...;` のラムダは `y.f()` と呼べない。`f(y)` と書く

```js
let length = xs.length;   // 変数 length と関数 length は共存する
xs.length;                // 関数の length
```

代償：同じ名前の変数と関数があると、書き方で呼ぶ先がエラーなしに変わる。

```js
let even? = x => true;
even?(3);    // true  （変数のラムダ）
3.even?();   // false （関数の even?）
```

Lisp-2 としては自然な挙動だが、小石になりうる。将来 constable（または inspector）で
「同じ名前の変数と関数がある」と注意できるようにする。

## 生成：`new` 演算子は廃止

`new Piyo()` はやめて、`Piyo.new()` にする（Ruby と同じ形）。

- 「静的メソッド」という特別な概念は足さない
- UFCS により `Piyo.new()` は `new(Piyo)` の書き換え。**型そのものを第1引数に受け取る総称関数**として書ける
- CLOS の `(make-instance 'piyo)` と同じ構造
- `new` は誰でも上書きできる普通の総称関数なので、マジックが残らない

```js
method new(t: Type[Piyo], name: String) {
  Piyo { name: name, size: 1 }
}

let piyo = Piyo.new('ぴよ');   // new(Piyo, 'ぴよ') と同じ
```

使い分け：

| 書き方 | 用途 |
|---|---|
| `Piyo { name: 'ぴよ' }`（レコードリテラル） | 素のデータを作るだけのとき |
| `Piyo.new('ぴよ')` | 初期値の計算やチェックを挟みたいとき |

## 型引数は `[]`

`Type<Piyo>` ではなく `Type[Piyo]`（Scala や Python の型ヒントと同じ形）。

- `<>` は比較演算子とぶつかる（`a < b > c` が曖昧になる。Rust はターボフィッシュ `::<>` で逃げている）
- `<>` はマクロのトークンの木で対応を保証できない。`[]` なら保証できる
- `Type[Piyo]` は「Piyo のインスタンス」ではなく「Piyo という型そのもの」を表す（Julia の `Type{Piyo}`、CLOS の `eql` 特定子に相当）

```js
method new(t: Type[Piyo], name: String) { ... }
let xs: List[Integer] = [1, 2, 3];
```

## interrogate：尋問ライブラリ（リフレクション）

```js
import interrogate;
```

- corpse から外した MOP の受け皿
  - **corpse**：オブジェクト指向を「使う」ためのライブラリ
  - **interrogate**：型や構造を「覗き見る・いじる」ためのライブラリ
- 普通の人は corpse だけ、沼に入りたい人だけ interrogate を import する
- 語彙は **Raku の大文字メソッド**から借りる

| 質問 | 吐かせるもの |
|---|---|
| `.WHAT` | 型 |
| `.WHO` | 定義したモジュール（陰謀の黒幕探し） |
| `.WHERE` | 定義の場所（ファイルと行番号） |
| `.HOW` | corpse のメタ情報。呼び出しで実際に走るメソッドの順番（`before` / `after` / `around` のデバッグ用） |
| `.WHY` | 付けておいたドキュメントコメント |

```js
piyo.WHAT;    // 型
piyo.HOW;     // corpse のメタ情報
speak.WHY;    // ドキュメントコメント
speak.WHERE;  // 定義の場所
```

- エディタの補完は内部で interrogate を呼ぶだけ、という作りにできる
- 名前案の名残：`RecordWhat[Piyo]`（「お前は何のレコードだ」）。エラーメッセージで使うのもあり

---

## 関数と変数

### `function` と `method`

| キーワード | 意味 |
|---|---|
| `function` | 普通の関数。ディスパッチしないし、後から増やせない |
| `method` | 総称関数に実装を足す |

```js
function double(x: Integer) { x * 2 }

method speak(self: Piyo) { 'ぴよ！' }
```

### `let`、シャドーイング、`let!`

- `var` は**知らない子**（予約語として認識はするが拒否し、`let` へ案内する）
- `let` は再代入不可
- 同じ名前で `let` し直す**シャドーイング**は可（Rust と同じ）。型が変わってもいい
- 本当に再代入が必要なときだけ **`let!`**。`!` は「副作用・変化あり」の印として、関数名（`setName!`）とも一貫する

```js
let input = readLine!();
let input = input.trim();
let input = Integer.parse(input);   // 型が変わってもいい

let! total = 0;
for x in xs {
  total = total + x;   // let! で宣言したものだけ再代入できる
}
```

注意点：

- シャドーイングは、外側の変数を使うつもりでうっかり隠す事故も生む。型が変わる場合や、ブロックの内側で外側の名前を隠す場合は警告してもいい
- F# では `let!` は非同期処理などの「待って束縛する」構文。`async` / `await` 的なものを入れるときに記法がぶつからないようにする

---

## アクセサ：統一アクセス原則

`piyo.name` がフィールドなのか、計算されたプロパティ（関数呼び出し）なのかは区別しない（Eiffel の統一アクセス原則）。

- レコードのフィールドを定義すると、同じ名前の総称関数が自動で作られる（CLOS の `:accessor` と同じ）
- `piyo.name` は常に `name(piyo)` の呼び出し
- あとから計算に差し替えたくなったら、`method name(p: Piyo)` を書くだけ。呼ぶ側は書き換え不要
- 速度が気になる場合は、レコードのアクセサだけコンパイラがインライン展開する
- 「重い処理が軽そうな見た目で走る」のは**書いた人が悪い**。言語は自由にさせて、取り締まりは警部の仕事

## セッター

レコードは不変なので、「書き換える」より「一部だけ変えた新しいレコードを作る」が基本。

| 書き方 | 中身 | 対象 |
|---|---|---|
| `piyo.name` | `name(piyo)` | すべて |
| `piyo with { name: ... }` | 新しいレコードを作る（C# の `with` 式） | レコード（不変） |
| `piyo.name = ...` | `setName!(piyo, ...)` | corpse のクラスなど可変なもの |

```js
let piyo2 = piyo with { name: 'ぴよぴよ' };   // 元の piyo はそのまま

piyo.name = 'ぴよぴよ';
// ↓ 展開される
setName!(piyo, 'ぴよぴよ');
```

- `name(piyo, 'ぴよ')` のように引数の数でゲッターとセッターを区別する案は**不採用**（引数を取るゲッターとぶつかり、代入だと気づきにくい）
- `setName!` も普通の総称関数なので、バリデーションを挟みたければ `method` を足すだけ（CLOS の `(setf name)`、Ruby の `name=` と同じ発想）
- 不変のレコードに `piyo.name = ...` と書いたらコンパイルエラー（警部の担当）

## 命名規則

- **基本は camelCase**：`setName!`、`callNextMethod`
- **識別子の末尾にだけ `?` と `!` を許す**（Scheme に寄った言語であることの印）
  - `?`：述語（`empty?`、`eq?`）
  - `!`：副作用あり（`setName!`）
  - 前に付く `!` は否定（`!done`）、識別子の末尾なら名前の一部
  - Ruby も同じ規約なので、JS 嫌いの人にもそれほど異質ではない
- **ケバブケースは我慢**：`a-b` が識別子になると引き算とぶつかり、JS に慣れた目には新しい小石になる。JS 嫌いの人のための言語でなければ採用していた
- **LiveScript 式の変換（`set-name` → `setName`）はボツ**：JS と同じ名前で話すための仕掛けだが、ConspireScript は altJS ではないので意味がない
- camelCase にする理由は「JS との互換性」ではなく「見た目の統一感」

## prelude

- `String`、`Boolean`、`Integer` などは、標準モジュールにある**普通の型**
- prelude としてどのファイルにも暗黙に import されているだけで、言語に組み込まれたマジックではない（Haskell・Rust の prelude、C# の暗黙的な `using`、Java の `java.lang` と同じ）
- 必要なら prelude を外したり、同じ名前で上書きしたりできる

## 真偽値：厳格式

`if` の条件には `Boolean` しか書けない。truthy / falsy は存在しない。

| 方式 | 内容 | 採否 |
|---|---|---|
| JS 式 | `0`、`''`、`null`、`NaN` も偽っぽい | 論外 |
| Scheme 式 | `#f` だけが偽、それ以外は全部真 | 不採用 |
| **厳格式** | 条件は `Boolean` のみ。`if count` はコンパイルエラー | **採用** |

```js
if count > 0 { ... }   // OK
if count { ... }       // コンパイルエラー
```

- Scheme 寄りの言語だが、ここは小石を取るほうを優先する
- `&&` と `||` も `Boolean` 専用
- JS の `name || 'ななし'` の代わりは、演算子を足さずに**メソッド**にする

```js
let label = name.orElse('ななし');
```

- `??` 演算子は不採用（識別子末尾の `?` とぶつかって読みにくい）
- `orElse` は普通の総称関数なので `void` 以外にも使い回せるし、考え方ごと JS にも持っていける

## 副作用の推論

厳密な判定は停止性問題・ライスの定理にぶつかるので不可能。ただし「疑わしきは副作用あり」とみなす控えめな推論なら、アノテーションなしでもかなりできる（Koka がこの方式）。

1. I/O や代入など根っこの副作用に、処理系が最初から印を付ける
2. それを呼ぶ関数にも印が付く
3. 呼び出しの連鎖をたどって伝播させる

難所：

- **総称関数**：どのメソッドに飛ぶかは実行時まで決まらず、後から副作用のある `method` が足されると判定が変わる
- **高階関数**：`map(xs, f)` は `f` の効果を受け継ぐ形にする必要がある
- **外の世界**：Wasm の外や JS の糊は無条件で「副作用あり」

落としどころとして、**総称関数の宣言にだけ効果を書かせる**。個々の `method` は推論に任せる。

```js
generic speak(x) pure;   // この総称関数に、副作用のあるメソッドは足せない
```

## 取り締まり：constable、inspector、profiler

| 名前 | 担当 | 性質 |
|---|---|---|
| **constable**（巡査） | `conspire` 本体（インタプリタ／ビルド）に組み込まれたエラーと最低限の警告 | 常に動く。目の前の違反だけ止める |
| **inspector**（警部） | 静的検査。決定できること・確実なことだけ | CI で落としていい |
| **profiler**（プロファイラー） | AI。「重そう」「名前と中身が合ってない」などの推測 | 助言のみ。CI は落とさない |

- RuboCop と同じく、言語は自由にさせて、行儀の悪さは別の警察が取り締まる
- 「重いかどうか」は静的には判定できない（ビジービーバー問題）。inspector が見るのは「重そうな気配」まで
  - `()` なしのアクセサの中で I/O や副作用のある関数を呼んでいる
  - `()` なしのアクセサの中にループや再帰がある
- 怪しいものは全部警告し、誤検知は alibi で黙らせる

```js
@alibi("キャッシュ済みなので軽い")
method total(o: Order) { ... }
```

- `@alibi` は「重そうな気配」への言い訳で、型検査は外さない。型の静的検査を外すのは別の注釈 `@unchecked("理由")`
  （実装メモの「静的検査」を参照）

- profiler は性能計測のプロファイラーと犯罪捜査のプロファイラーの掛け言葉。AI の判断は毎回同じとは限らず根拠を説明しきれないこともあるので、「見立てだけで逮捕はできない」

### constable（巡査）

constable と inspector の関係は、Rust のコンパイラ本体（rustc）の警告と Clippy の関係に近い。

| | constable | inspector |
|---|---|---|
| 所属 | `conspire` 本体 | 別ツール |
| 動くタイミング | 常に | 呼んだときだけ |
| 担当 | 法律違反（`var`、`==`、再代入、Boolean 以外の条件など） | マナー違反（規約、スタイル、重そうな気配） |
| 設定 | ほぼなし | ルールごとに ON / OFF |

JS の手癖は、予約語として「知ってはいるけど拒否する」扱いにして、正しい書き方へ案内する（Elm の親切なエラーメッセージの方向性）。

| JS の手癖 | 案内先 |
|---|---|
| `var` | `let` |
| `==` | `eq?` / `equal?` |
| `new Piyo()` | `Piyo.new()` |
| `cond ? a : b` | `if cond { a } else { b }` |
| `typeof x` | `x.WHAT` / `x is T` |
| `let` への再代入 | `let!` で宣言するか、`let` でシャドーイング |

### `--check`：普段は静か、呼んだときだけキャラが出る

「（＾ｖ＾） いつもでてくる constable って何者？」と言われないように、**普段は地味な `warning:` だけ**を出す。

```sh
$ conspire main.csp
warning: `var` is not supported. Use `let`.

$ conspire --check=constable main.csp
constable: `var` は知らない子です。
ConspireScript では変数の宣言に `let` を使います。
JS の `var` は関数スコープで巻き上げも起きるので、
ConspireScript では採用していません。

  3 | var count = 0;
      ^^^
  ヒント: let count = 0;
```

取り締まり役は `--check` 一本でまとめる。下に行くほど捜査が深く、時間もかかる。

```sh
conspire --check=constable   # 巡査：基本の違反を詳しく
conspire --check=inspector   # 警部：規約や重そうな気配まで
conspire --check=profiler    # プロファイラー：AI の見立て
```

- 自分で呼んだときだけキャラが出るので、業務で使っても「ふざけてる」と言われにくい
- 補助案：エラー番号を付けて、Rust の `rustc --explain` のように `conspire interrogate C0001` で詳しい事情を聞けるようにする

---

## 標準ライブラリの登場人物

| 名前 | 意味 | 役割 |
|---|---|---|
| **ConspireScript** | 陰謀 | 言語本体 |
| **corpse** | 死体 | なんちゃって CLOS |
| **interrogate** | 尋問 | リフレクション |
| **alibi**（案） | アリバイ | テストフレームワーク。「このコードはその時ちゃんと動いていた」と証明する。inspector の誤検知を黙らせる注釈にも使う |
| **constable** | 巡査 | `conspire` 本体に組み込まれた警告 |
| **inspector** | 警部 | 静的検査ツール（リンター） |
| **profiler** | プロファイラー | AI によるレビュー（助言のみ） |

陰謀（ConspireScript）を、警部（inspector）が尋問（interrogate）して、死体（corpse）を調べ、アリバイ（alibi）を確かめ、プロファイラー（profiler）が犯人像を描く。

## 共犯者（影響を受けた言語）

| 言語 | 持ち込んだもの |
|---|---|
| Scheme | 骨格（数値塔、述語、末尾呼び出し、マクロ） |
| JavaScript | 服（見た目） |
| Dylan | ご先祖（Lisp の中身に ALGOL の見た目、CLOS 風オブジェクト、衛生的マクロ） |
| CLOS | corpse の元ネタ |
| Julia | 型注釈でのディスパッチの書き方 |
| Rust | トークンの木によるマクロ、`if` 式 |
| C# | `is` によるパターンマッチ、`record` |
| D / Nim | UFCS |
| Ruby | `Piyo.new()` |
| Raku | 尋問の語彙（WHAT / WHO / WHERE / HOW / WHY） |
| Eiffel | 統一アクセス原則 |
| Koka | アノテーションなしの効果推論 |
| Ruby（RuboCop） | 言語とは別の警察が取り締まる、という分担 |

---

## マクロ

corpse の `class` をマジックなしで実現するために、マクロが必須になる。

- JS 風の構文では「どこからどこまでが一つの塊か」をパーサーが決める必要があり、S式よりかなり難しい
- **Rust の `macro_rules!` 方式**を採る：マクロはトークンの木を受け取り、トークンの木を返す
- `{}` `()` `[]` の対応だけはパーサーが保証する
- 先例
  - **Dylan**：中身は Lisp、見た目は ALGOL、CLOS 風オブジェクトと衛生的マクロ付き。ConspireScript のほぼ直系のご先祖
  - **Sweet.js**：JS にマクロを足そうとした試み
  - **Rust の `macro_rules!`**
- **corpse の `class` が最初の試金石**。きれいに書ければマクロ設計は合格、書けなければ設計をやり直す
  - 2026-12-14：`lib/corpse.csp` に 20 行ほどで書けた。呼び出しは印なし（`!` は識別子の末尾に取られているため）で、
    引数の範囲はパターンが決める。class のメソッドは受け手を明示する（`speak(self)`）。
    詳しくは [処理系の実装メモ](implementation.md) の「マクロ」

---

## 実行環境

### Wasm 言語にする

- **WasmGC**：クロージャやリストを自前の GC なしで扱える
- **Wasm の末尾呼び出し**：JS でお蔵入りした TCO をここで保証できる
- **どこでも動く**：サーバー（WASI）、ブラウザの Service Worker、エッジで同じバイナリが動く
- 先例：Guile Scheme を WasmGC にコンパイルする Hoot

### サーバーサイドに引きこもる（htmx + _hyperscript）

- ConspireScript は**サーバーで HTML を返すだけ**
- ブラウザ側は htmx の属性と _hyperscript に任せる
- Wasm が DOM に直接触れない弱点が、この割り切りでほとんど効かなくなる

```html
<button hx-post="/piyo" hx-swap="outerHTML">ぴよ</button>
```

※ WebForms の UpdatePanel と発想が近い（サーバー中心の部分更新）。htmx は ViewState なしでそれを素直にやり直したもの。

### オフライン：ConspireScript ワーカー

- 処理系を Wasm にして Service Worker の中で動かす
- htmx が投げたリクエストを Service Worker が横取りし、ローカルで HTML を返す
- オンラインでは本物のサーバー、オフラインではローカルのワーカーで、同じコードが動く

---

## ツール

| 項目 | 案 |
|---|---|
| コマンド | `conspire`（短縮名 `spire`） |
| REPL プロンプト | `conspire>` |
| 拡張子の候補 | `.csp` / `.spire` / `.cnsp`（`.cs` は C# とかぶるので不可） |
| エラーメッセージ | 「陰謀が露見しました」 |

```sh
conspire main.csp
conspire --repl
```

`cons` は、リストを作る関数と紛らわしいので使わない。

---

## 最初の Web アプリ：dossier（調書）

TODO アプリでは ConspireScript の売りがほとんど出ないので、**ミニ Wiki** を作る。名前は **dossier**（調書）。ページ一枚一枚が事件の調書、という見立て。

### 段階

| 段階 | 内容 |
|---|---|
| **M0 表示** | ページを読んで HTML を返すだけ。記法は最小限（見出し・段落・`[[リンク]]`） |
| **M1 編集** | htmx で編集フォームを出し、保存すると部分更新される |
| **M2 リンク** | `[[ページ名]]` でリンク。逆リンク（このページを参照しているページ一覧）も出す |
| **M3 履歴** | 版の一覧と差分表示 |
| **M4 オフライン** | Service Worker の中で同じ処理系を動かし、ネットがなくても読み書きできる |

### 確かめられること

- **履歴は不変レコードの副産物**：編集するたびに `page with { body: ... }` で新しい版ができ、古い版はそのまま残る
- **htmx + サーバーサイド HTML 生成**（M1）
- **「サーバーでもワーカーでも同じ Wasm が HTML を返す」構想**（M4）
- **保存先は総称関数で差し替える**

```js
method save(store: FileStore, page: Page) { ... }     // WASI：まずはファイル
method save(store: BrowserStore, page: Page) { ... }  // M4：IndexedDB
```

### 注意点

- Markdown をフルで実装すると沼になる。M0 では独自の最小記法にする
- 文字列処理まわりの標準ライブラリが要る。そこが最初の試練

---

## 未解決の論点・注意点

- **識別子の `?` とパーサー**：`?.`（オプショナルチェーン）を残すなら、「`?` の直後が `.` のときだけ別扱い」にするなどのルールが要る
- **`void` の定義**：TypeScript の `void` のように緩くすると、名前を変えただけの `undefined` になってしまう
- **JS との関係**：Service Worker の登録と Wasm の読み込みには数行の JS がどうしても必要。処理系が自動生成して隠すのが落としどころ
- **立ち位置**：「JS の親戚」路線（JS を混ぜられるが小石は残る）か、「知らない人」路線（境界でだけ話す。きれいだが孤独）か。現状は**知らない人路線**
- **向かない領域**：ドラッグ操作、ゲーム、細かいインタラクション（他のプロダクトに任せる）
- **総称関数と補完**：「このオブジェクトに何ができるか」がエディタの補完で見えにくい。Rust の trait のように、型ごとのメソッド一覧をツール側で引けるようにする必要がある
- **corpse の使われすぎ**：便利すぎるとみんな corpse ばかり使い、中核の設計が死体になる
- **マクロ**：JS 風の構文で衛生的マクロをどこまで実現できるかが最大の山
- ~~**UFCS とフィールド名の衝突**~~：統一アクセス原則で解決（`piyo.name` は常に `name(piyo)`）
- **総称関数と効果推論**：オープンな総称関数と効果推論は相性が悪い。`pure` 宣言でどこまで救えるか
- **`!` と `?` の字句解析**：識別子の末尾にだけ許すルールで、否定の `!`、オプショナルチェーンの `?.` と曖昧にならないか確認が要る

## 参考：JS の上で「JS を知らない顔」をしている言語

ClojureScript / Elm / PureScript / ReScript / Fable (F#) / Gleam
