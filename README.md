# conspire-script

JS 嫌いな人の JS よりちょっと良い言語のつもり。

**ConspireScript** は、見た目は JavaScript、中身は Scheme、実行は Wasm の言語です。
JS には一切触れずに、JS っぽく書けます。

> **Q. JavaScript とどういう関係ですか？**
> A. 知らない人です。

## コンセプト

- JS の「何でもなさそうなところでつまずく小石」を片付ける
- `if` も含めて全部が式。三項演算子はありません
- `==` はなく、`eq?` / `eqv?` / `equal?` で比較します
- 数値塔あり（整数は自動で多倍長に、分数は Rational のまま）
- truthy / falsy はなく、`if` の条件は `Boolean` だけ
- オブジェクトはレコード＋総称関数。クラスが欲しければ corpse（なんちゃって CLOS）を
- 衛生的マクロ（Rust の `macro_rules!` 方式）。corpse の `class` もマクロで書いてあります
- サーバーで HTML を返し、画面は htmx に任せる。苦手な領域は最初から担当外

## ちょっとだけ

```js
record Piyo { name: String, size: Integer }

method new(t: Type[Piyo], name: String) {
  Piyo { name: name, size: 1 }
}

method speak(self: Piyo) { 'ぴよ！' }

let piyo = Piyo.new('ぴよ');
let label = if eq?(piyo.name, 'ぴよ') { piyo.speak() } else { 'ぴよ…' };

1 / 3 + 1 / 6;   // => 1/2
```

## 処理系を動かす

Rust（stable）が必要です。

```sh
cargo run -- examples/piyo.csp              # 実行
cargo run -- examples/macros.csp            # マクロと corpse の class
cargo run -- --check=constable main.csp     # 巡査に詳しく事情を聞く
cargo run -- --unchecked main.csp           # 実行前の静的検査を飛ばす（実行時の検査は残る）
cargo run -- --repl                         # conspire> で対話
cargo run -- interrogate C0001              # エラー番号の説明
cargo test
```

処理系そのものを Wasm（WASI）にもビルドできます。

```sh
cargo build --release --target wasm32-wasip1
```

いま動く範囲は [処理系の実装メモ](docs/implementation.md) を見てください。

## 登場人物

| 名前 | 意味 | 役割 |
|---|---|---|
| **ConspireScript** | 陰謀 | 言語本体 |
| **corpse** | 死体 | なんちゃって CLOS |
| **interrogate** | 尋問 | リフレクション |
| **constable** | 巡査 | 処理系に組み込まれた警告 |
| **inspector** | 警部 | 静的検査ツール |
| **profiler** | プロファイラー | AI による見立て（助言のみ） |
| **alibi** | アリバイ | テストフレームワーク（案） |
| **dossier** | 調書 | 最初の Web アプリ（ミニ Wiki） |

## ドキュメント

- [設計メモ](docs/design.md)
- [処理系の実装メモ（M0）](docs/implementation.md)

## ライセンス

[Apache License 2.0](LICENSE)
