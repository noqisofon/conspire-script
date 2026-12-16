//! 値と型。

use crate::ast::{Expr, Param, Qualifier};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;

pub use dumpster::unsync::Gc;
use dumpster::{TraceWith, Visitor};

pub type Env = Gc<Scope>;

#[derive(Clone)]
pub struct Binding {
    pub value: Value,
    pub mutable: bool,
    /// `let! x: T` の注釈。代入のたびに確かめる（`let` は再代入できないので持たない）
    pub ty: Option<Rc<crate::ast::TypeExpr>>,
}

/// スコープは変数と関数の二本立て（Lisp-2 の折衷案）。
///
/// - `let`・引数・パターンの束縛・型の名前は**変数**
/// - `function` / `generic` / `method`・レコードのアクセサは**関数**
/// - `x.f` は関数だけを見る。裸の名前は、スコープごとに変数→関数の順で見る
pub struct Scope {
    pub vars: RefCell<HashMap<String, Binding>>,
    pub funcs: RefCell<HashMap<String, Value>>,
    pub parent: Option<Env>,
}

/// 変数への代入の結果
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AssignResult {
    Ok,
    Immutable,
    NotFound,
}

impl Scope {
    pub fn new(parent: Option<Env>) -> Env {
        live::inc(&live::SCOPES);
        Gc::new(Scope {
            vars: RefCell::new(HashMap::new()),
            funcs: RefCell::new(HashMap::new()),
            parent,
        })
    }
    /// 裸の名前：スコープごとに変数を先に、なければ関数を見る
    pub fn lookup(&self, name: &str) -> Option<Value> {
        if let Some(b) = self.vars.borrow().get(name) {
            return Some(b.value.clone());
        }
        if let Some(f) = self.funcs.borrow().get(name) {
            return Some(f.clone());
        }
        self.parent.as_ref().and_then(|p| p.lookup(name))
    }
    /// 変数だけを見る
    pub fn lookup_var(&self, name: &str) -> Option<Value> {
        if let Some(b) = self.vars.borrow().get(name) {
            return Some(b.value.clone());
        }
        self.parent.as_ref().and_then(|p| p.lookup_var(name))
    }
    /// `x.f` 用：関数だけを見る
    pub fn lookup_func(&self, name: &str) -> Option<Value> {
        if let Some(f) = self.funcs.borrow().get(name) {
            return Some(f.clone());
        }
        self.parent.as_ref().and_then(|p| p.lookup_func(name))
    }
    pub fn define(&self, name: &str, value: Value, mutable: bool) {
        self.vars.borrow_mut().insert(
            name.to_string(),
            Binding {
                value,
                mutable,
                ty: None,
            },
        );
    }
    /// 注釈つきの `let!`
    pub fn define_typed(&self, name: &str, value: Value, ty: Rc<crate::ast::TypeExpr>) {
        self.vars.borrow_mut().insert(
            name.to_string(),
            Binding {
                value,
                mutable: true,
                ty: Some(ty),
            },
        );
    }
    /// 一番近い変数 `name` の `let!` の注釈
    pub fn var_type(&self, name: &str) -> Option<Rc<crate::ast::TypeExpr>> {
        if let Some(b) = self.vars.borrow().get(name) {
            return b.ty.clone();
        }
        self.parent.as_ref().and_then(|p| p.var_type(name))
    }
    pub fn define_func(&self, name: &str, value: Value) {
        self.funcs.borrow_mut().insert(name.to_string(), value);
    }
    /// 代入
    pub fn assign(&self, name: &str, value: Value) -> AssignResult {
        if let Some(b) = self.vars.borrow_mut().get_mut(name) {
            if !b.mutable {
                return AssignResult::Immutable;
            }
            b.value = value;
            return AssignResult::Ok;
        }
        match &self.parent {
            Some(p) => p.assign(name, value),
            None => AssignResult::NotFound,
        }
    }
}

#[derive(Debug)]
pub struct TypeInfo {
    pub name: String,
    pub parent: Option<Rc<TypeInfo>>,
    /// レコードならフィールド名
    pub fields: Option<Vec<String>>,
    /// レコードならフィールドの型（静的検査が使う。候補の union、空なら分からない）。
    /// 自分自身や後から定義される型は指さない（`Rc` の循環を作らない）ので、そういう所は分からない扱い
    pub field_types: Vec<Vec<Spec>>,
    /// レコードなら、フィールドごとに省略できるか（`?wings`。省略すると void が入る）。親のフィールドも含む
    pub optional: Vec<bool>,
    pub module: String,
    pub line: u32,
}

impl TypeInfo {
    pub fn is_subtype_of(self: &Rc<Self>, other: &Rc<TypeInfo>) -> bool {
        if other.name == "Any" && other.parent.is_none() {
            return true;
        }
        let mut cur = Some(self.clone());
        while let Some(t) = cur {
            if Rc::ptr_eq(&t, other) {
                return true;
            }
            cur = t.parent.clone();
        }
        false
    }
    pub fn depth(&self) -> usize {
        let mut d = 0;
        let mut cur = self.parent.clone();
        while let Some(t) = cur {
            d += 1;
            cur = t.parent.clone();
        }
        d
    }
}

pub struct Record {
    pub ty: Rc<TypeInfo>,
    pub values: Vec<Value>,
}

/// リストの中身。`Vec<Value>` と同じように使える。
///
/// `first_gc` は `Gc` を含む最初の要素の位置（なければ長さ）。リストは不変なので作るときに一度だけ数える。
/// dumpster は参照を捨てるたびに中身を辿って `Gc` を探すので、これがないと
/// 整数だけの長いリストを参照するたびに O(長さ) かかる
pub struct ListData(Vec<Value>, usize);

impl std::ops::Deref for ListData {
    type Target = Vec<Value>;
    fn deref(&self) -> &Vec<Value> {
        &self.0
    }
}

pub struct Closure {
    pub name: String,
    pub params: Vec<Param>,
    pub body: Rc<Expr>,
    pub env: Env,
    pub line: u32,
    /// `function` の引数の型注釈（実行時に確かめる）。空なら確かめない
    pub checks: Vec<Spec>,
    /// 戻り値の型注釈（候補の union）。空なら確かめない
    pub ret: Vec<Spec>,
    /// 定義したモジュール（エラーの場所と `.WHO` に使う）
    pub module: Rc<str>,
}

pub type NativeFn = fn(&mut crate::interp::Interp, &[Value], u32) -> Result<Value, crate::diag::Diagnostic>;

#[derive(Clone)]
pub enum Imp {
    Closure(Gc<Closure>),
    Native(NativeFn),
    /// レコードのアクセサ（フィールドの位置）
    Accessor(usize),
}

/// ディスパッチの条件
#[derive(Clone, Debug)]
pub enum Spec {
    Any,
    /// この型（とその子孫）のインスタンス
    Instance(Rc<TypeInfo>),
    /// `Type[T]`：型 T（とその子孫）そのもの
    TypeOf(Rc<TypeInfo>),
    /// `void`
    Void,
}

#[derive(Clone)]
pub struct Method {
    pub specs: Vec<Spec>,
    /// 残りの引数を何個でも受け取る（組み込み用）
    pub variadic: bool,
    pub qualifier: Qualifier,
    pub imp: Imp,
    pub line: u32,
    /// 戻り値の型（組み込み用。候補の union）。静的検査が使う。`None` は分からない
    pub ret: Option<Vec<Spec>>,
    /// 定義したモジュール。別のモジュールが同じ条件のメソッドを足したらエラーにする
    pub module: Rc<str>,
}

pub struct Generic {
    pub name: String,
    pub methods: RefCell<Vec<Method>>,
    pub pure: bool,
    pub line: u32,
    /// 定義したモジュール
    pub module: Rc<str>,
}

impl Generic {
    pub fn new(name: &str, pure: bool, line: u32, module: Rc<str>) -> Gc<Generic> {
        Gc::new(Generic {
            name: name.to_string(),
            methods: Default::default(),
            pure,
            line,
            module,
        })
    }
}

/// `callNextMethod` の続き
pub struct NextMethod {
    pub generic: Gc<Generic>,
    pub args: Vec<Value>,
    pub arounds: Vec<Method>,
    pub befores: Vec<Method>,
    pub primaries: Vec<Method>,
    pub afters: Vec<Method>,
}

#[derive(Clone)]
pub enum Value {
    Void,
    Bool(bool),
    Int(BigInt),
    Rat(BigRational),
    Float(f64),
    Str(Rc<str>),
    List(Gc<ListData>),
    Record(Gc<Record>),
    Type(Rc<TypeInfo>),
    Closure(Gc<Closure>),
    Generic(Gc<Generic>),
    Native(&'static str, NativeFn),
    Next(Gc<NextMethod>),
    Console,
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Rc::from(s))
    }

    pub fn list(xs: Vec<Value>) -> Value {
        live::inc(&live::OTHERS);
        let first_gc = xs.iter().position(Value::holds_gc).unwrap_or(xs.len());
        Value::List(Gc::new(ListData(xs, first_gc)))
    }

    /// `Gc` を直接持つ値か（ゴミ集めで辿る必要があるか）
    pub fn holds_gc(&self) -> bool {
        matches!(
            self,
            Value::List(_) | Value::Record(_) | Value::Closure(_) | Value::Generic(_) | Value::Next(_)
        )
    }

    pub fn record(ty: Rc<TypeInfo>, values: Vec<Value>) -> Value {
        live::inc(&live::OTHERS);
        Value::Record(Gc::new(Record { ty, values }))
    }

    /// 有理数を正規化（分母 1 なら整数に）
    pub fn rational(r: BigRational) -> Value {
        if r.denom() == &BigInt::from(1) {
            Value::Int(r.numer().clone())
        } else {
            Value::Rat(r)
        }
    }

    /// `console.log` 用の表示（文字列は引用符なし）
    pub fn display(&self) -> String {
        match self {
            Value::Str(s) => s.to_string(),
            _ => self.repr(),
        }
    }

    /// REPL やリストの中の表示
    pub fn repr(&self) -> String {
        let mut s = String::new();
        self.write_repr(&mut s);
        s
    }

    fn write_repr(&self, out: &mut String) {
        match self {
            Value::Void => out.push_str("void"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Int(n) => write!(out, "{}", n).unwrap(),
            Value::Rat(r) => write!(out, "{}/{}", r.numer(), r.denom()).unwrap(),
            Value::Float(f) => out.push_str(&format_float(*f)),
            Value::Str(s) => {
                out.push('\'');
                for c in s.chars() {
                    match c {
                        '\'' => out.push_str("\\'"),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\t' => out.push_str("\\t"),
                        c => out.push(c),
                    }
                }
                out.push('\'');
            }
            Value::List(xs) => {
                out.push('[');
                for (i, x) in xs.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    x.write_repr(out);
                }
                out.push(']');
            }
            Value::Record(r) => {
                out.push_str(&r.ty.name);
                out.push_str(" { ");
                let names = r.ty.fields.as_ref().unwrap();
                for (i, (n, v)) in names.iter().zip(r.values.iter()).enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(n);
                    out.push_str(": ");
                    v.write_repr(out);
                }
                out.push_str(" }");
            }
            Value::Type(t) => out.push_str(&t.name),
            Value::Closure(c) => write!(out, "<function {}>", c.name).unwrap(),
            Value::Generic(g) => write!(out, "<generic {} ({} methods)>", g.name, g.methods.borrow().len()).unwrap(),
            Value::Native(n, _) => write!(out, "<builtin {}>", n).unwrap(),
            Value::Next(_) => out.push_str("<callNextMethod>"),
            Value::Console => out.push_str("<console>"),
        }
    }

    pub fn is_callable(&self) -> bool {
        matches!(
            self,
            Value::Closure(_) | Value::Generic(_) | Value::Native(..) | Value::Next(_)
        )
    }

    pub fn to_f64(&self) -> Option<f64> {
        match self {
            Value::Int(n) => n.to_f64(),
            Value::Rat(r) => r.to_f64(),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn is_zero(&self) -> bool {
        match self {
            Value::Int(n) => n.is_zero(),
            Value::Rat(r) => r.is_zero(),
            Value::Float(f) => *f == 0.0,
            _ => false,
        }
    }
}

pub fn format_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "+inf.0".into() } else { "-inf.0".into() }
    } else if f.fract() == 0.0 && f.abs() < 1e16 {
        format!("{:.1}", f)
    } else {
        format!("{}", f)
    }
}

// ---------------------------------------------------------------------------
// ゴミ集め（dumpster の循環回収つき参照カウント）
//
// 環境・クロージャ・総称関数・レコード・リストは `Gc` で持つ。`Gc` は普段は
// `Rc` と同じく参照カウントで解放し、循環（環境 ⇄ クロージャなど）は
// dumpster がときどき辿って回収する。辿り方を教えるのが下の `TraceWith`。
// `Gc` を含まない部品（`Rc<str>`・`Rc<TypeInfo>`・`Rc<Expr>`・数値）は辿らない。
// ---------------------------------------------------------------------------

/// `Gc` を一つも含まない型に、何もしない `TraceWith` を付ける
macro_rules! trace_nothing {
    ($($t:ty),*) => {
        $(unsafe impl<V: Visitor> TraceWith<V> for $t {
            fn accept(&self, _: &mut V) -> Result<(), ()> {
                Ok(())
            }
        })*
    };
}
trace_nothing!(TypeInfo, Spec);

unsafe impl<V: Visitor> TraceWith<V> for Value {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        match self {
            Value::List(xs) => xs.accept(v),
            Value::Record(r) => r.accept(v),
            Value::Closure(c) => c.accept(v),
            Value::Generic(g) => g.accept(v),
            Value::Next(n) => n.accept(v),
            Value::Void
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Rat(_)
            | Value::Float(_)
            | Value::Str(_)
            | Value::Type(_)
            | Value::Native(..)
            | Value::Console => Ok(()),
        }
    }
}

unsafe impl<V: Visitor> TraceWith<V> for Binding {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        self.value.accept(v)
    }
}

unsafe impl<V: Visitor> TraceWith<V> for Scope {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        // 親を先に辿る：dumpster は `Gc` を一つ見つけた時点で「Gc を含む」と判断するので、
        // 表を総なめせずに済む。借用中の RefCell は Err になり、「まだ生きている」と見なされる（安全側）
        self.parent.accept(v)?;
        self.vars.accept(v)?;
        self.funcs.accept(v)
    }
}

unsafe impl<V: Visitor> TraceWith<V> for Closure {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        self.env.accept(v)
    }
}

unsafe impl<V: Visitor> TraceWith<V> for Record {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        self.values.accept(v)
    }
}

unsafe impl<V: Visitor> TraceWith<V> for ListData {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        // `first_gc` より前の要素は `Gc` を含まないので飛ばす
        for x in &self.0[self.1..] {
            x.accept(v)?;
        }
        Ok(())
    }
}

unsafe impl<V: Visitor> TraceWith<V> for Imp {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        match self {
            Imp::Closure(c) => c.accept(v),
            Imp::Native(_) | Imp::Accessor(_) => Ok(()),
        }
    }
}

unsafe impl<V: Visitor> TraceWith<V> for Method {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        self.imp.accept(v)
    }
}

unsafe impl<V: Visitor> TraceWith<V> for Generic {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        self.methods.accept(v)
    }
}

unsafe impl<V: Visitor> TraceWith<V> for NextMethod {
    fn accept(&self, v: &mut V) -> Result<(), ()> {
        self.generic.accept(v)?;
        self.args.accept(v)?;
        self.arounds.accept(v)?;
        self.befores.accept(v)?;
        self.primaries.accept(v)?;
        self.afters.accept(v)
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        live::dec(&live::SCOPES);
    }
}

impl Drop for Closure {
    fn drop(&mut self) {
        live::dec(&live::CLOSURES);
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        live::dec(&live::OTHERS);
    }
}

impl Drop for ListData {
    fn drop(&mut self) {
        live::dec(&live::OTHERS);
    }
}

/// 生きている環境とクロージャの数（リークのテスト用）。スレッドごとに数える
pub mod live {
    use std::cell::Cell;
    use std::thread::LocalKey;

    thread_local! {
        pub static SCOPES: Cell<usize> = const { Cell::new(0) };
        pub static CLOSURES: Cell<usize> = const { Cell::new(0) };
        /// レコードとリスト（自動回収の間隔を決めるのに使う）
        pub static OTHERS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn inc(k: &'static LocalKey<Cell<usize>>) {
        k.with(|c| c.set(c.get() + 1));
    }
    pub(crate) fn dec(k: &'static LocalKey<Cell<usize>>) {
        k.with(|c| c.set(c.get().saturating_sub(1)));
    }

    pub fn scopes() -> usize {
        SCOPES.with(|c| c.get())
    }
    pub fn closures() -> usize {
        CLOSURES.with(|c| c.get())
    }
    /// 自動回収の間隔の下限（`Gc` をこの回数捨てるまでは回収しない）
    pub const MIN_COLLECT_INTERVAL: usize = 1 << 12;

    /// 自動回収の条件：前回から捨てた `Gc` の数が、生きているオブジェクトの 2 倍
    /// （下限 [`MIN_COLLECT_INTERVAL`]）を超えたら回収する。回収は生きているものを辿るので、
    /// 間隔をヒープの大きさに比例させれば償却 O(1) になる。
    ///
    /// dumpster の既定の条件（`n_gcs_existing` を使う）は使わない。dumpster 2.1.0 では
    /// 循環を回収しても `n_gcs_existing` が減らず、回収の間隔がどんどん開いて
    /// 結局メモリが増え続けるため（80 万回のループで 600MB 超）。
    fn collect_condition(info: &dumpster::unsync::CollectInfo) -> bool {
        let objects = scopes() + closures() + OTHERS.with(|c| c.get());
        info.n_gcs_dropped_since_last_collect() > MIN_COLLECT_INTERVAL.max(objects * 2)
    }

    pub(crate) fn install_collect_condition() {
        dumpster::unsync::set_collect_condition(collect_condition);
    }

    /// 循環も含めて、今回収できるものを全部回収する
    pub fn collect() {
        dumpster::unsync::collect();
    }
}
