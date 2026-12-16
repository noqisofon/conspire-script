//! 構文木。ConspireScript では全部が式。

use num_bigint::BigInt;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub enum TypeExpr {
    /// `_` または注釈なし
    Any,
    /// `Piyo`、`string`
    Named(String),
    /// `Type[Piyo]` / `List[Integer]`
    Apply(String, Vec<TypeExpr>),
    /// `String | void`
    Union(Vec<TypeExpr>),
    /// `void`
    Void,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    /// レコードの省略できるフィールド（`?wings: Integer`）。省略すると void が入る。引数では常に false
    pub optional: bool,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Wildcard,
    Void,
    Bind(String),
    Literal(Box<Expr>),
    /// `Piyo`、`Piyo p`、`Piyo { name, size: s }`、`string s`
    Type {
        ty: TypeExpr,
        bind: Option<String>,
        fields: Option<Vec<(String, Pattern)>>,
    },
    /// `[x, y, ...rest]`
    List {
        items: Vec<Pattern>,
        rest: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum Qualifier {
    Primary,
    Before,
    After,
    Around,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Void,
    Bool(bool),
    Int(BigInt),
    Float(f64),
    Str(Rc<str>),
    Ident(String),
    List(Vec<Expr>),
    /// `Piyo { name: 'ぴよ', size: 1 }`
    RecordLit {
        name: String,
        fields: Vec<(String, Expr)>,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// `x.f(args)` → `f(x, args)`（UFCS）。`call` が false なら `x.f` → `f(x)`
    Member {
        recv: Box<Expr>,
        name: String,
        args: Vec<Expr>,
        call: bool,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    With {
        target: Box<Expr>,
        fields: Vec<(String, Expr)>,
    },
    Is {
        expr: Box<Expr>,
        pat: Pattern,
    },
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Option<Box<Expr>>,
    },
    Block(Vec<Stmt>, Option<Box<Expr>>),
    Lambda {
        params: Vec<Param>,
        body: Rc<Expr>,
    },
    For {
        var: String,
        iter: Box<Expr>,
        body: Box<Expr>,
    },
    While {
        cond: Box<Expr>,
        body: Box<Expr>,
    },
    /// `return 式` / `return`（値は void）。一番内側の function / method / ラムダから抜ける
    Return(Option<Box<Expr>>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Gt,
    Le,
    Ge,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        mutable: bool,
        ty: Option<TypeExpr>,
        value: Expr,
        line: u32,
        col: u32,
    },
    Assign {
        name: String,
        value: Expr,
        line: u32,
        col: u32,
    },
    /// `piyo.name = v` → `setName!(piyo, v)`
    SetMember {
        recv: Expr,
        name: String,
        value: Expr,
        line: u32,
        col: u32,
    },
    Function {
        name: String,
        params: Vec<Param>,
        /// 戻り値の型注釈（`function f(x): String { ... }`）。書かなければ None
        ret: Option<TypeExpr>,
        body: Rc<Expr>,
        line: u32,
    },
    Generic {
        name: String,
        params: Vec<String>,
        pure: bool,
        line: u32,
    },
    Method {
        name: String,
        qualifier: Qualifier,
        params: Vec<Param>,
        /// 戻り値の型注釈（`method speak(self: Piyo): String { ... }`）。書かなければ None
        ret: Option<TypeExpr>,
        body: Rc<Expr>,
        doc: Option<String>,
        line: u32,
    },
    Record {
        name: String,
        parent: Option<String>,
        fields: Vec<Param>,
        line: u32,
    },
    /// `import corpse;` / `import 'honi';` / `import 'honi' { find };`
    Import {
        module: ModRef,
        /// `{ ... }` で絞った名前（名前, 行, 桁）。None なら公開名を全部
        names: Option<Vec<(String, u32, u32)>>,
        line: u32,
        col: u32,
    },
    /// `export 文`：モジュールの一番外側の定義を公開する
    Export {
        stmt: Box<Stmt>,
        line: u32,
        col: u32,
    },
    Expr(Expr),
    /// `@unchecked("理由") 文`：中の静的検査を止め、実行時の検査に任せる
    Unchecked {
        reason: String,
        stmt: Box<Stmt>,
    },
}

/// import するモジュール
#[derive(Debug, Clone)]
pub enum ModRef {
    /// 標準ライブラリ：`import corpse;`、`import conspire.base;`
    Std(String),
    /// ファイル：`import 'honi';`（import を書いたファイルから見た `honi.csp`）
    File(String),
}

impl ModRef {
    /// エラーメッセージ用の名前
    pub fn display(&self) -> String {
        match self {
            ModRef::Std(n) => n.clone(),
            ModRef::File(p) => format!("'{}'", p),
        }
    }
}
