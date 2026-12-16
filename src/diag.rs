//! constable（巡査）の診断。
//!
//! 普段は地味な `error:` を一行だけ出し、`--check=constable` のときだけ
//! 日本語で詳しい事情とヒントを出す。`conspire interrogate C0001` で
//! エラー番号ごとの説明も引ける。

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Code {
    Syntax,
    Runtime,
    Var,
    DoubleEquals,
    NotEquals,
    NewOperator,
    Ternary,
    TypeofInstanceof,
    NullUndefined,
    This,
    LetReassign,
    NonBooleanCondition,
    NullishCoalescing,
    ImmutableRecord,
    Class,
    MaybeVoid,
    TypeMismatch,
    NoMethod,
    Arity,
    Module,
    Undefined,
    UnknownField,
    MissingField,
    FieldTypeMismatch,
    ReturnOutside,
    ReturnMismatch,
}

impl Code {
    pub fn number(self) -> &'static str {
        match self {
            Code::Syntax => "C0000",
            Code::Var => "C0001",
            Code::DoubleEquals => "C0002",
            Code::NotEquals => "C0003",
            Code::NewOperator => "C0004",
            Code::Ternary => "C0005",
            Code::TypeofInstanceof => "C0006",
            Code::NullUndefined => "C0007",
            Code::This => "C0008",
            Code::LetReassign => "C0009",
            Code::NonBooleanCondition => "C0010",
            Code::NullishCoalescing => "C0011",
            Code::ImmutableRecord => "C0012",
            Code::Class => "C0013",
            Code::MaybeVoid => "C0014",
            Code::TypeMismatch => "C0015",
            Code::NoMethod => "C0016",
            Code::Arity => "C0017",
            Code::Module => "C0018",
            Code::Undefined => "C0019",
            Code::UnknownField => "C0020",
            Code::MissingField => "C0021",
            Code::FieldTypeMismatch => "C0022",
            Code::ReturnOutside => "C0023",
            Code::ReturnMismatch => "C0024",
            Code::Runtime => "C1000",
        }
    }

    pub fn all() -> &'static [Code] {
        &[
            Code::Var,
            Code::DoubleEquals,
            Code::NotEquals,
            Code::NewOperator,
            Code::Ternary,
            Code::TypeofInstanceof,
            Code::NullUndefined,
            Code::This,
            Code::LetReassign,
            Code::NonBooleanCondition,
            Code::NullishCoalescing,
            Code::ImmutableRecord,
            Code::Class,
            Code::MaybeVoid,
            Code::TypeMismatch,
            Code::NoMethod,
            Code::Arity,
            Code::Module,
            Code::Undefined,
            Code::UnknownField,
            Code::MissingField,
            Code::FieldTypeMismatch,
            Code::ReturnOutside,
            Code::ReturnMismatch,
        ]
    }

    pub fn from_number(n: &str) -> Option<Code> {
        Code::all().iter().copied().find(|c| c.number().eq_ignore_ascii_case(n))
    }

    /// 普段の一行メッセージ（`{}` は arg で置き換える）
    fn short(self) -> &'static str {
        match self {
            Code::Var => "`var` is not supported. Use `let`.",
            Code::DoubleEquals => "`{}` is not supported. Use `eq?` / `equal?`.",
            Code::NotEquals => "`{}` is not supported. Use `!equal?(a, b)`.",
            Code::NewOperator => "`new {}(...)` is not supported. Use `{}.new(...)`.",
            Code::Ternary => "`? :` is not supported. Use `if cond { a } else { b }`.",
            Code::TypeofInstanceof => "`{}` is not supported. Use `x.WHAT` or `x is T`.",
            Code::NullUndefined => "`{}` is not supported. Use `void`.",
            Code::This => "`this` is not supported. Name the receiver as a parameter.",
            Code::LetReassign => "cannot assign twice to `{}`. Declare it with `let!` or shadow it with `let`.",
            Code::NonBooleanCondition => "condition must be a Boolean, found {}.",
            Code::NullishCoalescing => "`??` is not supported. Use `x.orElse(default)`.",
            Code::ImmutableRecord => "records are immutable. Use `{} with { field: value }`.",
            Code::Class => "`class` comes from corpse. Add `import corpse;`, or use `record` and `method`.",
            Code::MaybeVoid => "`{}` may be void here. Check it with `is` first.",
            Code::TypeMismatch => "`{}` should be {}, but it is {}.",
            Code::NoMethod => "no method accepts `{}`.",
            Code::Arity => "`{}` takes {} argument(s), but {} were given.",
            Code::Undefined => "`{}` is not defined.",
            Code::UnknownField => "`{}` has no field `{}`.",
            Code::MissingField => "`{}` is missing field(s) {}.",
            Code::FieldTypeMismatch => "`{}` should be {}, but it is {}.",
            Code::ReturnOutside => "`return` can only be used inside a function, method or lambda.",
            Code::ReturnMismatch => "`{}` should return {}, but it returns {}.",
            Code::Syntax | Code::Runtime | Code::Module => "{}",
        }
    }

    /// `--check=constable` のときの詳しい説明
    fn long(self) -> &'static str {
        match self {
            Code::Var => {
                "`var` は知らない子です。\nConspireScript では変数の宣言に `let` を使います。\nJS の `var` は関数スコープで巻き上げも起きるので、\nConspireScript では採用していません。"
            }
            Code::DoubleEquals => {
                "`{}` は知らない子です。\nJS の `==` は型変換の規則が複雑で、小石の産地です。\nConspireScript では比較を3段階の述語で書きます。\n  eq?(a, b)     同じものか\n  eqv?(a, b)    同じ値か（数値は型まで同じ）\n  equal?(a, b)  構造まで同じか"
            }
            Code::NotEquals => "`{}` は知らない子です。\n否定は述語に `!` を付けて書きます。",
            Code::NewOperator => {
                "`new` 演算子は廃止しました。\n`{}.new(...)` は `new({}, ...)` の書き換えで、`new` は普通の総称関数です。\n初期化を変えたければ `method new(t: Type[{}], ...)` を足してください。"
            }
            Code::Ternary => {
                "三項演算子 `? :` は廃止しました。\n`if` は式なので、そのまま値を返せます。\n`?` は識別子の末尾（`empty?` など）にだけ使えます。"
            }
            Code::TypeofInstanceof => {
                "`{}` は知らない子です。\n型を知りたいときは `x.WHAT`、判定したいときは `x is T` を使います。"
            }
            Code::NullUndefined => {
                "`{}` は知らない子です。\nConspireScript には「ない」を表す値が `void` ひとつだけあります。"
            }
            Code::This => {
                "`this` は存在しません。\n振る舞いはレコードの外の総称関数に置き、受け手は普通の引数として名前を付けます。\n  method speak(self: Piyo) { ... }"
            }
            Code::LetReassign => {
                "`{}` は `let` で宣言されているので、再代入できません。\n本当に再代入が必要なら `let!` で宣言してください。\n新しい値に同じ名前を付けたいだけなら、`let` でシャドーイングできます。"
            }
            Code::NonBooleanCondition => {
                "条件には Boolean しか書けません（ここでは {} でした）。\nConspireScript には truthy / falsy がありません。\n`if count > 0` や `if !empty?(xs)` のように書いてください。"
            }
            Code::NullishCoalescing => {
                "`??` は採用していません（識別子末尾の `?` とぶつかって読みにくいため）。\n代わりに総称関数 `orElse` を使います。"
            }
            Code::ImmutableRecord => "レコードは不変です。\n一部だけ変えたいときは、新しいレコードを作ってください。",
            Code::Class => {
                "`class` は言語の中核ではなく、OOP ライブラリ corpse のマクロです。\n使うときはファイルの先頭で `import corpse;` してください。\ncorpse の `class` は `record` と `method` に展開されるので、直接そう書いてもかまいません。"
            }
            Code::MaybeVoid => {
                "`{}` は void かもしれません。\n`else` のない `if` や `T | void` の値は、使う前に `is` で確かめてください。\n  if x is void { ... } else { x.length }\n  if x is String s { s.length }\n  x.orElse('なし')\n実行してみないと分からない場合は、`@unchecked(\"理由\")` を付けると実行時の検査に任せられます。"
            }
            Code::TypeMismatch => {
                "`{}` は {} と宣言されていますが、ここでは {} です。\n型注釈は実行時にも確かめられるので、このままでは実行中に止まります。\n（`List[T]` の `T` だけは実行時には確かめていないので、このまま進むと注釈と違う要素が入ります）"
            }
            Code::ReturnMismatch => {
                "`{}` は {} を返すと宣言されていますが、ここでは {} を返しています。\n戻り値の型注釈（`function f(x): String { ... }`）は、`return` の値と本体の最後の式の両方に効きます。\n実行時にも確かめられるので、このままでは実行中に止まります。"
            }
            Code::NoMethod => {
                "`{}` を受け取るメソッドがありません。\n`x.f(a)` は `f(x, a)` の書き換えで、どのメソッドに飛ぶかは引数の型で決まります。\n足りなければ `method` を足してください。\n型は `conspire interrogate` や `f.HOW` で確かめられます。"
            }
            Code::Arity => "`{}` は引数を {} 個取りますが、{} 個渡されています。",
            Code::Undefined => {
                "`{}` はここから見える所に定義されていません（打ち間違いか、`let` / `function` / `import` の書き忘れかもしれません）。\n変数と関数は、定義したブロックの中（と、その内側）からだけ見えます。\n`x.f` の `f` は関数（function / generic / method / レコードのアクセサ）だけから探します。変数に入れた関数は `f(x)` と書いてください。\n実行時にしか分からない名前なら、`@unchecked(\"理由\")` を付けると実行時の検査に任せられます。"
            }
            Code::UnknownField => {
                "`{}` にフィールド `{}` はありません。\nレコードリテラル `T { ... }` には、`record T` で宣言したフィールド（親のフィールドを含む）だけを書けます。"
            }
            Code::FieldTypeMismatch => {
                "フィールド `{}` は {} と宣言されていますが、ここでは {} です。\nレコードのフィールドの型注釈は、今は実行時には確かめていません。このまま進むと、注釈と違う値がレコードに入ります。"
            }
            Code::ReturnOutside => {
                "`return` は function / method / ラムダの中でだけ使えます。\n`return` は一番内側の関数から抜けます（`for` や `while` の中で書いても、その関数ごと抜けます）。\nファイルの一番外側やブロックの値を途中で決めたいときは、`if` の値を使ってください。\n  let x = if c { 1 } else { 2 };"
            }
            Code::MissingField => {
                "`{}` を作るにはフィールド {} も必要です。\nレコードリテラル `T { ... }` では、`?` の付いていないフィールドにはすべて値を書きます（`?` 付きは省略すると void）。"
            }
            Code::Module => {
                "{}\n1 ファイルが 1 モジュールです。公開する名前には `export` を付け、使う側は `import 'honi';` で読み込みます。\n別々のモジュールから同じ名前が来るとエラーになります。`import 'honi' { find };` のように名前を絞ってください。\n総称関数にメソッドを足したいときは、その総称関数を import してから `method` を書きます（別々に宣言した同じ名前の総称関数はまとめません）。\n同じファイルは一度だけ読み込まれ、循環する import はエラーです。"
            }
            Code::Syntax | Code::Runtime => "{}",
        }
    }

    fn hint(self) -> Option<&'static str> {
        match self {
            Code::Var => Some("let {src}"),
            Code::DoubleEquals => Some("equal?(a, b)"),
            Code::NotEquals => Some("!equal?(a, b)"),
            Code::Ternary => Some("if cond { a } else { b }"),
            Code::NullishCoalescing => Some("x.orElse(default)"),
            Code::LetReassign => Some("let! {} = ..."),
            Code::ImmutableRecord => Some("let {} = {} with { field: value };"),
            Code::Class => Some("import corpse;"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: Code,
    pub line: u32,
    pub col: u32,
    pub len: u32,
    pub args: Vec<String>,
    /// 起きたファイル（import したモジュールの中なら、そのファイル）。None なら実行したファイル
    /// （`Box` にしているのは `Result` を小さく保つため。評価器の再帰の深さに効く）
    pub file: Option<Box<String>>,
}

impl Diagnostic {
    pub fn new(code: Code, line: u32, col: u32, len: usize) -> Self {
        Diagnostic {
            code,
            line,
            col,
            len: len.min(u32::MAX as usize) as u32,
            args: vec![],
            file: None,
        }
    }
    /// モジュール（import / export）の決まりに反した
    pub fn module(msg: impl Into<String>, line: u32, col: u32) -> Self {
        Diagnostic::new(Code::Module, line, col, 1).arg(&msg.into())
    }
    pub fn syntax(msg: &str, line: u32, col: u32) -> Self {
        Diagnostic::new(Code::Syntax, line, col, 1).arg(msg)
    }
    pub fn runtime(msg: impl Into<String>, line: u32) -> Self {
        Diagnostic {
            code: Code::Runtime,
            line,
            col: 0,
            len: 0,
            args: vec![crate::macros::strip_marks_in(&msg.into())],
            file: None,
        }
    }
    /// 起きたファイルを付ける（もう付いていればそのまま）
    pub fn in_file(mut self, file: &str) -> Self {
        if self.file.is_none() {
            self.file = Some(Box::new(file.to_string()));
        }
        self
    }
    pub fn arg(mut self, a: &str) -> Self {
        self.args.push(crate::macros::strip_marks_in(a));
        self
    }

    fn fill(&self, template: &str) -> String {
        let mut out = String::new();
        let mut rest = template;
        let mut i = 0;
        while let Some(p) = rest.find("{}") {
            out.push_str(&rest[..p]);
            let a = self.args.get(i).or(self.args.last()).cloned().unwrap_or_default();
            out.push_str(&a);
            i += 1;
            rest = &rest[p + 2..];
        }
        out.push_str(rest);
        out
    }

    /// 「もしかして」の候補（未定義の名前・知らないフィールドのとき、最後の引数）
    fn did_you_mean(&self) -> Option<&str> {
        let i = match self.code {
            Code::Undefined => 1,
            Code::UnknownField => 2,
            _ => return None,
        };
        self.args.get(i).map(String::as_str)
    }

    pub fn is_runtime(&self) -> bool {
        self.code == Code::Runtime
    }

    /// 普段の出力
    pub fn render_short(&self, file: &str) -> String {
        let label = match self.code {
            Code::Runtime => "陰謀が露見しました",
            _ => "error",
        };
        let num = match self.code {
            Code::Syntax | Code::Runtime => String::new(),
            c => format!("[{}]", c.number()),
        };
        let loc = if self.col > 0 {
            format!("{}:{}:{}", file, self.line, self.col)
        } else if self.line > 0 {
            format!("{}:{}", file, self.line)
        } else {
            file.to_string()
        };
        let hint = match self.did_you_mean() {
            Some(s) => format!(" Did you mean `{}`?", s),
            None => String::new(),
        };
        format!(
            "{}{}: {}{}\n  --> {}",
            label,
            num,
            self.fill(self.code.short()),
            hint,
            loc
        )
    }

    /// `--check=constable` の出力
    pub fn render_constable(&self, file: &str, src: &str) -> String {
        let mut out = format!("constable: {}\n", self.fill(self.code.long()));
        if self.line > 0
            && let Some(text) = src.lines().nth(self.line as usize - 1)
        {
            let gutter = format!("{:>3} | ", self.line);
            out.push_str(&format!("\n{}{}\n", gutter, text));
            if self.col > 0 {
                let pad: String = text
                    .chars()
                    .take(self.col as usize - 1)
                    .map(|c| {
                        if c == '\t' {
                            '\t'
                        } else if c.is_ascii() {
                            ' '
                        } else {
                            '　'
                        }
                    })
                    .collect();
                out.push_str(&format!(
                    "{}{}{}\n",
                    " ".repeat(gutter.len()),
                    pad,
                    "^".repeat(self.len.max(1) as usize)
                ));
            }
            if let Some(s) = self.did_you_mean() {
                out.push_str(&format!("  もしかして: `{}`\n", s));
            }
            if let Some(h) = self.code.hint() {
                let src_after = if self.col > 0 {
                    text.chars()
                        .skip(self.col as usize - 1 + self.len as usize)
                        .collect::<String>()
                } else {
                    String::new()
                };
                let h = self.fill(h).replace("{src}", src_after.trim());
                out.push_str(&format!("  ヒント: {}\n", h));
            }
        }
        out.push_str(&format!(
            "  ({} / 詳しくは `conspire interrogate {}`)",
            file,
            self.code.number()
        ));
        out
    }
}

/// `conspire interrogate C0001`
pub fn explain(number: &str) -> Option<String> {
    let code = Code::from_number(number)?;
    let d = Diagnostic {
        code,
        line: 0,
        col: 0,
        len: 0,
        args: vec!["…".into()],
        file: None,
    };
    Some(format!(
        "{}: {}\n\n{}",
        code.number(),
        d.fill(code.short()),
        d.fill(code.long())
    ))
}
