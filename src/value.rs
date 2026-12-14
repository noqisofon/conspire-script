//! 値と型。

use crate::ast::{Expr, Param, Qualifier};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;

pub type Env = Rc<Scope>;

pub struct Binding {
    pub value: Value,
    pub mutable: bool,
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

impl Scope {
    pub fn new(parent: Option<Env>) -> Env {
        Rc::new(Scope {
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
        self.vars
            .borrow_mut()
            .insert(name.to_string(), Binding { value, mutable });
    }
    pub fn define_func(&self, name: &str, value: Value) {
        self.funcs.borrow_mut().insert(name.to_string(), value);
    }
    /// 代入。Ok(true) 成功 / Ok(false) let で宣言されている / Err 見つからない
    pub fn assign(&self, name: &str, value: Value) -> Result<bool, ()> {
        if let Some(b) = self.vars.borrow_mut().get_mut(name) {
            if !b.mutable {
                return Ok(false);
            }
            b.value = value;
            return Ok(true);
        }
        match &self.parent {
            Some(p) => p.assign(name, value),
            None => Err(()),
        }
    }
}

#[derive(Debug)]
pub struct TypeInfo {
    pub name: String,
    pub parent: Option<Rc<TypeInfo>>,
    /// レコードならフィールド名
    pub fields: Option<Vec<String>>,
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

pub struct Closure {
    pub name: String,
    pub params: Vec<Param>,
    pub body: Rc<Expr>,
    pub env: Env,
    pub line: u32,
    /// `function` の引数の型注釈（実行時に確かめる）。空なら確かめない
    pub checks: Vec<Spec>,
}

pub type NativeFn = fn(&mut crate::interp::Interp, &[Value], u32) -> Result<Value, crate::diag::Diagnostic>;

#[derive(Clone)]
pub enum Imp {
    Closure(Rc<Closure>),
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
}

pub struct Generic {
    pub name: String,
    pub methods: RefCell<Vec<Method>>,
    pub pure: bool,
    pub line: u32,
}

/// `callNextMethod` の続き
pub struct NextMethod {
    pub generic: Rc<Generic>,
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
    List(Rc<Vec<Value>>),
    Record(Rc<Record>),
    Type(Rc<TypeInfo>),
    Closure(Rc<Closure>),
    Generic(Rc<Generic>),
    Native(&'static str, NativeFn),
    Next(Rc<NextMethod>),
    Console,
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Rc::from(s))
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
