//! 実行前の静的検査（漸進的な型と `is` による絞り込み）。
//!
//! マクロを展開した後の構文木を、実行する前に一度だけ辿る。
//!
//! - **型が分かる所だけ見る**：注釈、リテラル、レコード、アクセサの戻り値から型を付ける。
//!   分からない値（注釈のない引数、`let!`、組み込み関数の戻り値など）は `Any` として黙って通す
//! - **確実に失敗が見える所だけ止める**：「void かもしれない値に `.` で関数を呼ぶ」
//!   「注釈と合わない値を `let` する」「どのメソッドも受け取れない呼び出し」など。
//!   union の型は「どの候補でも通る」ことを求める（`String | void` なら void のときも通ること）
//! - **`is` で絞り込む**：`if x is void { ... } else { x.length }` の else では x は void でない
//! - `@unchecked("理由")` を付けた文の中は検査しない。`conspire --unchecked` なら丸ごと飛ばす。
//!   どちらでも実行時の型検査はそのまま残る

use crate::ast::*;
use crate::diag::{Code, Diagnostic};
use crate::interp::Interp;
use crate::value::{Imp, Spec, TypeInfo, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// 型の候補の一つ
#[derive(Clone, Debug)]
enum Atom {
    Void,
    /// この型（とその子孫）のインスタンス
    Inst(Rc<TypeInfo>),
    /// 型そのもの（`Type[T]`）
    TypeOf(Rc<TypeInfo>),
    /// 分からない値。`Any` と違って union に入れられるので、「分からないか void」（`_ | void`）を表せる
    Unknown,
    /// リスト（要素の型つき）。要素が分からなければ `Any`、空リストなら空の union。
    /// リストは書き換えられないので、`List[Piyo]` は `List[Bird]` として通る（共変）。
    /// 実行時は要素の型を見ないので、`is List[Integer]` の要素の型は捨てる
    List(Box<Ty>),
}

/// 静的な型。`Any` は「分からない」（漸進的な型の dynamic）。
/// `Union` が空なら、その値はここに来ない（絞り込みで候補がなくなった）
#[derive(Clone, Debug)]
enum Ty {
    Any,
    Union(Vec<Atom>),
}

impl Ty {
    fn one(a: Atom) -> Ty {
        Ty::Union(vec![a])
    }
    fn void() -> Ty {
        Ty::one(Atom::Void)
    }
    fn has_void(&self) -> bool {
        matches!(self, Ty::Union(xs) if xs.iter().any(|a| matches!(a, Atom::Void)))
    }
    fn is_never(&self) -> bool {
        matches!(self, Ty::Union(xs) if xs.is_empty())
    }
}

fn same_atom(a: &Atom, b: &Atom) -> bool {
    match (a, b) {
        (Atom::Void, Atom::Void) | (Atom::Unknown, Atom::Unknown) => true,
        (Atom::List(x), Atom::List(y)) => same_ty(x, y),
        (Atom::Inst(x), Atom::Inst(y)) | (Atom::TypeOf(x), Atom::TypeOf(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

fn same_ty(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Any, Ty::Any) => true,
        (Ty::Union(xs), Ty::Union(ys)) => xs.len() == ys.len() && xs.iter().all(|x| ys.iter().any(|y| same_atom(x, y))),
        _ => false,
    }
}

fn join(a: Ty, b: Ty) -> Ty {
    match (a, b) {
        // 分からない値と void かもしれない値を合わせたら、void の可能性は残す
        (Ty::Any, Ty::Union(xs)) | (Ty::Union(xs), Ty::Any) => {
            if xs.iter().any(|a| matches!(a, Atom::Void)) {
                Ty::Union(vec![Atom::Unknown, Atom::Void])
            } else {
                Ty::Any
            }
        }
        (Ty::Any, Ty::Any) => Ty::Any,
        (Ty::Union(mut xs), Ty::Union(ys)) => {
            for y in ys {
                // リスト同士は要素の型を合わせる（`List[Integer] | List[String]` → `List[Integer | String]`）
                if let Atom::List(ey) = &y
                    && let Some(i) = xs.iter().position(|x| matches!(x, Atom::List(_)))
                {
                    let Atom::List(ex) = &xs[i] else { unreachable!() };
                    xs[i] = Atom::List(Box::new(join((**ex).clone(), (**ey).clone())));
                    continue;
                }
                if !xs.iter().any(|x| same_atom(x, &y)) {
                    xs.push(y);
                }
            }
            Ty::Union(xs)
        }
    }
}

fn atom_name(a: &Atom) -> String {
    match a {
        Atom::Void => "void".into(),
        Atom::Unknown => "_".into(),
        Atom::Inst(t) => t.name.clone(),
        Atom::TypeOf(t) => format!("Type[{}]", t.name),
        Atom::List(e) => match &**e {
            Ty::Any => "List".into(),
            Ty::Union(xs) if xs.is_empty() => "List".into(),
            e => format!("List[{}]", ty_name(e)),
        },
    }
}

fn ty_name(t: &Ty) -> String {
    match t {
        Ty::Any => "_".into(),
        Ty::Union(xs) => xs.iter().map(atom_name).collect::<Vec<_>>().join(" | "),
    }
}

/// 関数の名前空間にあるもの（プログラム全体と prelude を名前で集めたもの）
enum FnInfo {
    /// `function`：引数の型と戻り値の型（注釈がなければ `Any`）
    Function(Vec<(String, Ty)>, Ty),
    /// 総称関数：主メソッドの一覧
    Generic(Vec<SMethod>),
    /// 分からない（同じ名前の function と generic がある、ネイティブ関数など）
    Unknown,
}

struct SMethod {
    specs: Vec<Ty>,
    variadic: bool,
    /// 戻り値の型（アクセサならフィールドの型、注釈があればその型）。None は分からない
    ret: Option<Ty>,
    /// 要素の型で戻り値が決まる組み込みのリスト関数（`first` など）
    list_rule: Option<ListRule>,
}

/// 組み込みのリスト関数の戻り値（第 1 引数のリストの要素の型 `T` から決まる）
#[derive(Clone, Copy, PartialEq)]
enum ListRule {
    /// `List[T]`（`rest` / `reverse` / `sort` / `filter`）
    Same,
    /// `List[T | 足した値]`（`push`）
    Push,
    /// `T | void`（`first` / `last` / `find`。空なら void）
    ElemOrVoid,
}

fn list_rule(name: &str) -> Option<ListRule> {
    match name {
        "rest" | "reverse" | "sort" | "filter" => Some(ListRule::Same),
        "push" => Some(ListRule::Push),
        "first" | "last" | "find" => Some(ListRule::ElemOrVoid),
        _ => None,
    }
}

#[derive(Clone)]
struct Var {
    ty: Ty,
    mutable: bool,
    /// `let!` の注釈の型（注釈がなければ `Any`）。代入やループで絞り込みを崩すときはここまで戻す
    decl: Option<Ty>,
}

#[derive(Default)]
struct Frame {
    vars: HashMap<String, Var>,
    /// このブロックで定義された function / generic / method の名前（裸の名前の解決用）
    funcs: HashSet<String>,
    /// このブロックで（どこかで）`let` / `record` する名前。まだ束縛していなくても、
    /// 中の関数やラムダが後から呼ばれれば見えるので「定義されている」とみなす（未定義の名前の検査用）
    declared: HashSet<String>,
    /// このフレームの中（と、その内側の順に実行される所）で代入した `let!` の名前。
    /// フレームを抜けるときに、外側の絞り込みを代入後の型（か注釈の型）に直すのに使う
    assigned: HashSet<String>,
}

/// レコードの型と、フィールドの（名前, 型）
type RecordTy = (Rc<TypeInfo>, Vec<(String, Ty)>);
/// 条件から分かる「変数 → 型」
type Facts = Vec<(String, Ty)>;

/// プログラムに書かれた method の（引数, 修飾子, 戻り値の型注釈）
type MethodDef = (Vec<Param>, Qualifier, Option<TypeExpr>);
/// プログラムに書かれた function の（引数, 戻り値の型注釈）
type FunctionDef = (Vec<Param>, Option<TypeExpr>);

struct RecordDef {
    parent: Option<String>,
    fields: Vec<Param>,
}

pub struct Checker<'a> {
    it: &'a Interp,
    /// プログラムに書かれたレコード（名前 → 定義）。同じ名前が二つあれば None
    record_defs: HashMap<String, Option<RecordDef>>,
    records: HashMap<String, Option<RecordTy>>,
    fns: HashMap<String, FnInfo>,
    frames: Vec<Frame>,
    /// `void?` が組み込みのままか（利用者がメソッドや関数を足していないか）
    void_pred_is_builtin: bool,
    /// `is` の左辺の型（式の場所 → 型）。条件の束縛を求めるときに使う
    is_subject: HashMap<*const Expr, Ty>,
    /// `@unchecked` の中（と、型だけ知りたいとき）にいる深さ
    quiet: usize,
    /// function / method / ラムダの中にいる深さ（`return` が使えるか）
    fn_depth: usize,
    /// 一番内側の function / method の（名前, 戻り値の型注釈）。注釈がない関数とラムダは None
    ret_stack: Vec<Option<(String, Ty)>>,
    /// `error!` が組み込みのままか（そうなら呼び出しの後ろには進まない）
    error_is_builtin: bool,
    /// 関数やラムダの中から代入される `let!` の名前。いつ書き換わるか分からないので絞り込まない
    closure_assigned: HashSet<String>,
    errors: Vec<Diagnostic>,
}

/// 文の列を検査する。最初に見つけた違反を返す
pub fn check(it: &Interp, stmts: &[Stmt], tail: Option<&Expr>) -> Result<(), Diagnostic> {
    let mut c = Checker {
        it,
        record_defs: HashMap::new(),
        records: HashMap::new(),
        fns: HashMap::new(),
        frames: vec![Frame::default()],
        quiet: 0,
        fn_depth: 0,
        ret_stack: vec![],
        error_is_builtin: true,
        closure_assigned: HashSet::new(),
        void_pred_is_builtin: true,
        is_subject: HashMap::new(),
        errors: vec![],
    };
    c.collect(stmts, tail);
    c.block(stmts, tail, false);
    match c.errors.into_iter().next() {
        Some(d) => Err(d),
        None => Ok(()),
    }
}

impl<'a> Checker<'a> {
    // -------------------------------------------------------------- 下調べ

    /// プログラム全体からレコードと関数の定義を集める（入れ子の中も含めて、名前で）。
    /// 多めに集めるほど「メソッドがない」と言いにくくなるので、安全側に倒れる
    fn collect(&mut self, stmts: &[Stmt], tail: Option<&Expr>) {
        let mut methods: HashMap<String, Vec<MethodDef>> = HashMap::new();
        let mut functions: HashMap<String, Vec<FunctionDef>> = HashMap::new();
        let mut generics: HashSet<String> = HashSet::new();
        {
            let mut v = Collector {
                records: &mut self.record_defs,
                methods: &mut methods,
                functions: &mut functions,
                generics: &mut generics,
            };
            for s in stmts {
                v.stmt(s);
            }
            if let Some(e) = tail {
                v.expr(e);
            }
        }
        let rt_void_builtin = match self.it.globals.lookup_func("void?") {
            Some(Value::Generic(g)) => {
                let ms = g.methods.borrow();
                ms.len() == 1
                    && &*ms[0].module == crate::module::BASE
                    && matches!(ms[0].qualifier, Qualifier::Primary)
                    && matches!(ms[0].imp, Imp::Native(_))
            }
            _ => false,
        };
        self.void_pred_is_builtin =
            rt_void_builtin && !methods.contains_key("void?") && !functions.contains_key("void?");
        self.error_is_builtin = !methods.contains_key("error!")
            && !functions.contains_key("error!")
            && !generics.contains("error!")
            && match self.it.globals.lookup_func("error!") {
                // 組み込みのメソッドだけ（REPL の前の入力でメソッドを足していない）
                Some(Value::Generic(g)) => g.methods.borrow().iter().all(|m| matches!(m.imp, Imp::Native(_))),
                Some(Value::Native(..)) => true,
                _ => false,
            };
        {
            let mut v = ClosureAssigned {
                out: &mut self.closure_assigned,
                locals: vec![],
            };
            for s in stmts {
                v.stmt(s);
            }
            if let Some(e) = tail {
                v.expr(e);
            }
        }
        let names: Vec<String> = self.record_defs.keys().cloned().collect();
        for n in names {
            self.record(&n, &mut vec![]);
        }

        let mut all: HashSet<String> = HashSet::new();
        all.extend(methods.keys().cloned());
        all.extend(functions.keys().cloned());
        all.extend(generics.iter().cloned());
        for (_, fields) in self.records.values().flatten() {
            for (f, _) in fields {
                all.insert(f.clone());
            }
        }

        // レコードのアクセサ（フィールド名 → (型, フィールドの型)）
        let mut accessors: HashMap<String, Vec<(Rc<TypeInfo>, Ty)>> = HashMap::new();
        let mut unknown_records = false;
        for rec in self.records.values() {
            match rec {
                Some((ty, fields)) => {
                    // 自分のフィールドだけ（親のフィールドは親の型で受け取れる）
                    let own: HashSet<&str> = match self.record_defs.get(&ty.name) {
                        Some(Some(d)) => d.fields.iter().map(|p| p.name.as_str()).collect(),
                        _ => HashSet::new(),
                    };
                    for (f, fty) in fields {
                        if own.contains(f.as_str()) {
                            accessors.entry(f.clone()).or_default().push((ty.clone(), fty.clone()));
                        }
                    }
                }
                None => unknown_records = true,
            }
        }
        // 同じ名前のレコードが二つあるなど型の分からないレコードがあると、そのアクセサも分からない。
        // どのフィールドがそれかは record_defs から引けないので、レコードのフィールド名をすべて Unknown にする（安全側）
        let mut clashing_fields: HashSet<String> = HashSet::new();
        if unknown_records {
            let mut v = FieldNames(&mut clashing_fields);
            for s in stmts {
                v.stmt(s);
            }
            if let Some(e) = tail {
                v.expr(e);
            }
        }

        for name in all {
            if clashing_fields.contains(&name) {
                self.fns.insert(name, FnInfo::Unknown);
                continue;
            }
            let rt = self.it.globals.lookup_func(&name);
            let fs = functions.get(&name);
            let has_generic_side = methods.contains_key(&name)
                || generics.contains(&name)
                || accessors.contains_key(&name)
                || matches!(rt, Some(Value::Generic(_)));
            let info = match fs {
                Some(defs) if defs.len() == 1 && !has_generic_side && rt.is_none() => FnInfo::Function(
                    defs[0]
                        .0
                        .iter()
                        .map(|p| (p.name.clone(), self.type_expr(&p.ty)))
                        .collect(),
                    defs[0].1.as_ref().map(|t| self.type_expr(t)).unwrap_or(Ty::Any),
                ),
                Some(_) => FnInfo::Unknown,
                None => {
                    let mut ms = match &rt {
                        Some(Value::Generic(g)) => match self.runtime_methods(&name, g) {
                            Some(ms) => ms,
                            None => {
                                self.fns.insert(name, FnInfo::Unknown);
                                continue;
                            }
                        },
                        Some(_) => {
                            self.fns.insert(name, FnInfo::Unknown);
                            continue;
                        }
                        None => vec![],
                    };
                    for (params, qualifier, ret) in methods.get(&name).into_iter().flatten() {
                        if matches!(qualifier, Qualifier::Primary) {
                            ms.push(SMethod {
                                specs: params.iter().map(|p| self.spec_ty(&p.ty)).collect(),
                                variadic: false,
                                ret: ret.as_ref().map(|t| self.type_expr(t)),
                                list_rule: None,
                            });
                        }
                    }
                    for (ty, fty) in accessors.get(&name).into_iter().flatten() {
                        ms.push(SMethod {
                            specs: vec![Ty::one(Atom::Inst(ty.clone()))],
                            variadic: false,
                            ret: Some(fty.clone()),
                            list_rule: None,
                        });
                    }
                    // `:around` は戻り値を差し替えられるので、一つでもあれば戻り値の型は分からない
                    if methods
                        .get(&name)
                        .is_some_and(|ds| ds.iter().any(|(_, q, _)| matches!(q, Qualifier::Around)))
                    {
                        for m in &mut ms {
                            m.ret = None;
                            m.list_rule = None;
                        }
                    }
                    FnInfo::Generic(ms)
                }
            };
            self.fns.insert(name, info);
        }
    }

    /// 実行中のインタプリタ（prelude と REPL のグローバル）にある総称関数のメソッド
    fn runtime_methods(&self, name: &str, g: &crate::value::Gc<crate::value::Generic>) -> Option<Vec<SMethod>> {
        let ms = g.methods.borrow();
        // `:around` は戻り値を差し替えられるので、一つでもあれば戻り値の型は分からない
        let around = ms.iter().any(|m| matches!(m.qualifier, Qualifier::Around));
        let mut out = vec![];
        for m in ms.iter() {
            if !matches!(m.qualifier, Qualifier::Primary) {
                continue;
            }
            out.push(SMethod {
                specs: m.specs.iter().map(|s| self.ty_of_spec(s)).collect(),
                variadic: m.variadic,
                // REPL で前に定義したレコードのアクセサは、フィールドの型が分からない
                ret: match (&m.imp, &m.ret) {
                    _ if around => None,
                    // import したレコードのアクセサは、定義したときに覚えたフィールドの型を使う
                    (Imp::Accessor(i), _) => Some(match m.specs.first() {
                        Some(Spec::Instance(t)) => self.field_ty(t, *i),
                        _ => Ty::Any,
                    }),
                    // 組み込みの戻り値の型（`indexOf` の `Integer | void` など）
                    (_, Some(specs)) => Some(specs.iter().map(|s| self.ty_of_spec(s)).reduce(join).unwrap_or(Ty::Any)),
                    _ => None,
                },
                list_rule: match &m.imp {
                    Imp::Native(_) if !around && &*m.module == crate::module::BASE => list_rule(name),
                    _ => None,
                },
            });
        }
        Some(out)
    }

    /// 実行時の型が覚えているフィールドの型（分からなければ Any）
    fn field_ty(&self, t: &Rc<TypeInfo>, i: usize) -> Ty {
        let base = match t.field_types.get(i) {
            Some(specs) if !specs.is_empty() => {
                specs.iter().map(|s| self.ty_of_spec(s)).reduce(join).unwrap_or(Ty::Any)
            }
            _ => Ty::Any,
        };
        if t.optional.get(i).copied().unwrap_or(false) {
            join(base, Ty::void())
        } else {
            base
        }
    }

    fn ty_of_spec(&self, s: &Spec) -> Ty {
        match s {
            Spec::Any => Ty::Any,
            Spec::Void => Ty::void(),
            Spec::Instance(t) => self.inst(t.clone()),
            Spec::TypeOf(t) => Ty::one(Atom::TypeOf(t.clone())),
        }
    }

    fn inst(&self, t: Rc<TypeInfo>) -> Ty {
        if Rc::ptr_eq(&t, &self.it.types.any) {
            Ty::Any
        } else if Rc::ptr_eq(&t, &self.it.types.void) {
            Ty::void()
        } else if Rc::ptr_eq(&t, &self.it.types.list) {
            // 要素の型の分からないリスト
            Ty::one(Atom::List(Box::new(Ty::Any)))
        } else {
            Ty::one(Atom::Inst(t))
        }
    }

    fn list_of(&self, elem: Ty) -> Ty {
        Ty::one(Atom::List(Box::new(elem)))
    }

    /// リストの要素の型（リストの候補の要素を合わせたもの）。void の候補は見ない
    /// （void は別に C0014 で止めるか、パターンに当てはまらない）。
    /// `strings` なら String の候補の要素は String（`for` と添字）。それ以外の候補があれば分からない
    fn elem_of(&self, t: &Ty, strings: bool) -> Ty {
        let Ty::Union(xs) = t else { return Ty::Any };
        let mut out = Ty::Union(vec![]);
        for a in xs {
            match a {
                Atom::List(e) => out = join(out, (**e).clone()),
                Atom::Void => {}
                Atom::Inst(x) if strings && Rc::ptr_eq(x, &self.it.types.string) => out = join(out, Ty::one(a.clone())),
                _ => return Ty::Any,
            }
        }
        // 空リストの要素は「来ない」だが、`let! acc = [];` のように後から足すことが多いので分からない扱いにする
        if out.is_never() {
            return Ty::Any;
        }
        out
    }

    /// レコードの型を（親から順に）作る
    fn record(&mut self, name: &str, seen: &mut Vec<String>) -> Option<RecordTy> {
        if let Some(r) = self.records.get(name) {
            return r.clone();
        }
        let def = match self.record_defs.get(name) {
            Some(Some(d)) => (d.parent.clone(), d.fields.clone()),
            _ => {
                self.records.insert(name.to_string(), None);
                return None;
            }
        };
        if seen.iter().any(|s| s == name) {
            return None;
        }
        seen.push(name.to_string());
        let (parent, mut fields) = match &def.0 {
            None => (Some(self.it.types.record.clone()), vec![]),
            Some(p) => {
                if self.record_defs.contains_key(p) {
                    match self.record(p, seen) {
                        Some((t, f)) => (Some(t), f),
                        None => {
                            self.records.insert(name.to_string(), None);
                            return None;
                        }
                    }
                } else {
                    // REPL で前に定義したレコードなど：フィールドの型は分からない
                    match self.it.globals.lookup_var(p) {
                        Some(Value::Type(t)) if t.fields.is_some() => {
                            let f = t
                                .fields
                                .clone()
                                .unwrap()
                                .into_iter()
                                .enumerate()
                                .map(|(i, n)| (n, self.field_ty(&t, i)))
                                .collect();
                            (Some(t), f)
                        }
                        _ => {
                            self.records.insert(name.to_string(), None);
                            return None;
                        }
                    }
                }
            }
        };
        let ty = Rc::new(TypeInfo {
            name: name.to_string(),
            parent,
            fields: None,
            field_types: vec![],
            optional: vec![],
            module: String::new(),
            line: 0,
        });
        // フィールドの型は自分自身を指すこともあるので、型を登録してから解決する
        self.records.insert(name.to_string(), Some((ty.clone(), vec![])));
        for p in &def.1 {
            let mut t = self.type_expr(&p.ty);
            // `?wings: Integer` は省略すると void なので `Integer | void`
            if p.optional {
                t = join(t, Ty::void());
            }
            fields.push((p.name.clone(), t));
        }
        let r = Some((ty, fields));
        self.records.insert(name.to_string(), r.clone());
        r
    }

    // -------------------------------------------------------------- 型の名前

    fn named(&self, name: &str) -> Option<Rc<TypeInfo>> {
        if let Some(t) = self.it.types.reserved(name) {
            return Some(t);
        }
        match self.records.get(name) {
            Some(Some((t, _))) => return Some(t.clone()),
            Some(None) => return None,
            None => {}
        }
        match self.it.globals.lookup_var(name) {
            Some(Value::Type(t)) => Some(t),
            _ => None,
        }
    }

    /// 型注釈 → 型。解決できない名前は `Any`（実行時に教える）
    fn type_expr(&self, t: &TypeExpr) -> Ty {
        match t {
            TypeExpr::Any => Ty::Any,
            TypeExpr::Void => Ty::void(),
            TypeExpr::Named(n) => match self.named(n) {
                Some(t) => self.inst(t),
                None => Ty::Any,
            },
            TypeExpr::Apply(n, args) if n == "Type" => match args.as_slice() {
                [TypeExpr::Named(inner)] => match self.named(inner) {
                    Some(t) => Ty::one(Atom::TypeOf(t)),
                    None => Ty::Any,
                },
                _ => Ty::Any,
            },
            TypeExpr::Apply(n, args) => match self.named(n) {
                Some(t) if Rc::ptr_eq(&t, &self.it.types.list) && args.len() == 1 => {
                    self.list_of(self.type_expr(&args[0]))
                }
                Some(t) => self.inst(t),
                None => Ty::Any,
            },
            TypeExpr::Union(alts) => {
                let mut acc = Ty::Union(vec![]);
                for a in alts {
                    acc = join(acc, self.type_expr(a));
                }
                acc
            }
        }
    }

    /// `is` のパターンの型。実行時は `List[T]` の `T` を見ないので捨てる
    fn pattern_ty(&self, t: &TypeExpr) -> Ty {
        match self.type_expr(t) {
            Ty::Union(xs) => Ty::Union(
                xs.into_iter()
                    .map(|a| match a {
                        Atom::List(_) => Atom::List(Box::new(Ty::Any)),
                        other => other,
                    })
                    .collect(),
            ),
            Ty::Any => Ty::Any,
        }
    }

    /// メソッドの引数の型（ディスパッチ条件）。`|` は実行時にエラーになるので Any にしておく
    fn spec_ty(&self, t: &TypeExpr) -> Ty {
        match t {
            TypeExpr::Union(_) => Ty::Any,
            other => self.type_expr(other),
        }
    }

    // -------------------------------------------------------------- 互換性

    fn sub(&self, a: &Rc<TypeInfo>, b: &Rc<TypeInfo>) -> bool {
        a.is_subtype_of(b)
    }

    /// a の値が b として通る可能性があるか（実行時には子孫の型かもしれないので、どちら向きの継承でもよい）
    fn atom_compat(&self, a: &Atom, b: &Atom) -> bool {
        let tt = &self.it.types.type_;
        let list = Atom::Inst(self.it.types.list.clone());
        match (a, b) {
            (Atom::Unknown, _) | (_, Atom::Unknown) => true,
            // 要素の候補がすべて相手の要素の型に収まること
            (Atom::List(x), Atom::List(y)) => self.fits(x, y),
            (Atom::List(_), _) => self.atom_compat(&list, b),
            (_, Atom::List(_)) => self.atom_compat(a, &list),
            (Atom::Void, Atom::Void) => true,
            (Atom::Inst(x), Atom::Inst(y)) => self.sub(x, y) || self.sub(y, x),
            (Atom::TypeOf(x), Atom::TypeOf(y)) => self.sub(x, y) || self.sub(y, x),
            (Atom::TypeOf(_), Atom::Inst(y)) | (Atom::Inst(y), Atom::TypeOf(_)) => self.sub(tt, y) || self.sub(y, tt),
            _ => false,
        }
    }

    /// 型 b が atom a を受け取る可能性があるか
    fn accepts(&self, b: &Ty, a: &Atom) -> bool {
        match b {
            Ty::Any => true,
            Ty::Union(bs) => bs.iter().any(|x| self.atom_compat(a, x)),
        }
    }

    /// 引数の型の並びを受け取るメソッドがありうるか
    fn possible(&self, m: &SMethod, args: &[Ty]) -> bool {
        let arity = if m.variadic {
            args.len() >= m.specs.len()
        } else {
            args.len() == m.specs.len()
        };
        arity
            && m.specs.iter().zip(args).all(|(s, a)| match a {
                Ty::Any => true,
                Ty::Union(xs) => xs.iter().any(|x| self.accepts(s, x)),
            })
    }

    // -------------------------------------------------------------- 報告

    fn report(&mut self, d: Diagnostic) {
        if self.quiet == 0 {
            self.errors.push(d);
        }
    }

    // -------------------------------------------------------------- スコープ

    fn push(&mut self) {
        self.frames.push(Frame::default());
    }
    /// 一度だけ、順に実行されるフレーム（ブロック）を抜ける。中で代入した `let!` は、代入後の型のまま外へ持ち出す
    fn pop_seq(&mut self) {
        let f = self.frames.pop().unwrap();
        for n in &f.assigned {
            if f.declared.contains(n) {
                continue;
            }
            if let Some(v) = f.vars.get(n) {
                let ty = v.ty.clone();
                self.reassigned(n, ty);
            }
        }
    }
    /// 実行されないかもしれない・何度も実行されるフレーム（`&&` の右辺、ループ、関数）を抜ける。
    /// 中で代入した `let!` は、外では注釈の型に戻す
    fn pop(&mut self) {
        let f = self.frames.pop().unwrap();
        for n in &f.assigned {
            if f.declared.contains(n) {
                continue;
            }
            self.widen(n);
        }
    }
    /// `let!` の `n` を注釈の型に戻す（外側の絞り込みを捨てる）
    fn widen(&mut self, n: &str) {
        if let Some(v) = self.var(n)
            && let Some(d) = v.decl.clone()
        {
            self.reassigned(n, d);
        }
    }
    /// `let!` の `n` が今のフレームで型 `ty` になった（代入やフレームを抜けた結果）
    fn reassigned(&mut self, n: &str, ty: Ty) {
        let Some(v) = self.var(n) else { return };
        if !v.mutable {
            return;
        }
        let ty = if self.closure_assigned.contains(n) {
            v.decl.clone().unwrap_or(Ty::Any)
        } else {
            ty
        };
        let decl = v.decl.clone();
        let f = self.frames.last_mut().unwrap();
        f.vars.insert(
            n.to_string(),
            Var {
                ty,
                mutable: true,
                decl,
            },
        );
        f.assigned.insert(n.to_string());
    }
    /// プログラムの中の変数（REPL の前の入力や prelude は含めない）
    fn var(&self, name: &str) -> Option<&Var> {
        self.frames.iter().rev().find_map(|f| f.vars.get(name))
    }
    fn bind(&mut self, name: &str, ty: Ty, mutable: bool) {
        self.frames.last_mut().unwrap().vars.insert(
            name.to_string(),
            Var {
                ty,
                mutable,
                decl: if mutable { Some(Ty::Any) } else { None },
            },
        );
    }
    /// 絞り込みに使える変数なら、その今の型。`let` と引数、関数から代入されない `let!`
    fn narrowable(&self, name: &str) -> Option<Ty> {
        match self.var(name) {
            Some(v) if !v.mutable => Some(v.ty.clone()),
            Some(v) if !self.closure_assigned.contains(name) => Some(v.ty.clone()),
            Some(_) => None,
            None => match self.runtime_var(name) {
                Some((t, false)) => Some(t),
                _ => None,
            },
        }
    }
    /// function / method / ラムダの本体に入る。本体はいつ呼ばれるか分からないので、
    /// 外の `let!` の絞り込みは注釈の型に戻しておく
    fn enter_fn(&mut self) {
        let mut outer: HashMap<String, Ty> = HashMap::new();
        for f in &self.frames {
            for (n, v) in &f.vars {
                match (&v.decl, v.mutable) {
                    (Some(d), true) => {
                        outer.insert(n.clone(), d.clone());
                    }
                    _ => {
                        outer.remove(n);
                    }
                }
            }
        }
        self.frames.push(Frame::default());
        self.fn_depth += 1;
        for (n, d) in outer {
            let v = Var {
                ty: d.clone(),
                mutable: true,
                decl: Some(d),
            };
            self.frames.last_mut().unwrap().vars.insert(n, v);
        }
    }
    fn exit_fn(&mut self) {
        // 関数の中から外の let! への代入は closure_assigned に入っているので、外へ持ち出すものはない
        self.frames.pop();
        self.fn_depth -= 1;
    }

    fn runtime_var(&self, name: &str) -> Option<(Ty, bool)> {
        // REPL のグローバルと prelude
        let mut scope = Some(self.it.globals.clone());
        while let Some(s) = scope {
            if let Some(b) = s.vars.borrow().get(name) {
                let ty = if b.mutable { Ty::Any } else { self.value_ty(&b.value) };
                return Some((ty, b.mutable));
            }
            scope = s.parent.clone();
        }
        None
    }

    fn value_ty(&self, v: &Value) -> Ty {
        match v {
            Value::Type(t) => Ty::one(Atom::TypeOf(t.clone())),
            Value::Record(_) => Ty::Any, // REPL で定義し直したレコードと区別できないので
            other => self.inst(self.it.type_of(other)),
        }
    }

    /// 裸の名前：スコープごとに変数→関数。変数として見つかれば Some(型)、関数なら None
    fn bare(&self, name: &str) -> Option<Ty> {
        for f in self.frames.iter().rev() {
            if let Some(v) = f.vars.get(name) {
                return Some(v.ty.clone());
            }
            if f.funcs.contains(name) {
                return None;
            }
        }
        // プログラムの中の関数は、グローバルの変数より先に定義を集めてあるので、
        // REPL の変数と同じ名前なら変数とみなす（分からない側へ倒す）
        if let Some((t, _)) = self.runtime_var(name) {
            return Some(t);
        }
        None
    }

    // -------------------------------------------------------------- 文

    fn block(&mut self, stmts: &[Stmt], tail: Option<&Expr>, new_frame: bool) -> Ty {
        if new_frame {
            self.push();
        }
        // function / method はブロックの頭から見える（実行時は順番だが、検査では名前を引くだけ）
        for s in stmts {
            let s = unwrap_unchecked(s);
            match s {
                Stmt::Function { name, .. } | Stmt::Generic { name, .. } | Stmt::Method { name, .. } => {
                    self.frames.last_mut().unwrap().funcs.insert(name.clone());
                }
                Stmt::Record { name, fields, .. } => {
                    let f = self.frames.last_mut().unwrap();
                    f.declared.insert(name.clone());
                    for x in fields {
                        f.funcs.insert(x.name.clone());
                    }
                }
                Stmt::Let { name, .. } => {
                    self.frames.last_mut().unwrap().declared.insert(name.clone());
                }
                _ => {}
            }
        }
        // 途中の文で必ず抜ける（`return`、`error!`）なら、このブロックは値を返さない
        let mut diverges = false;
        for s in stmts {
            diverges |= self.stmt(s);
        }
        let t = match tail {
            Some(e) => self.expr(e),
            None => Ty::void(),
        };
        if new_frame {
            self.pop_seq();
        }
        if diverges { Ty::Union(vec![]) } else { t }
    }

    /// 文を検査する。必ずそこで抜ける（後ろに進まない）なら true
    fn stmt(&mut self, s: &Stmt) -> bool {
        match s {
            Stmt::Export { stmt, .. } => return self.stmt(stmt),
            Stmt::Unchecked { stmt, .. } => {
                self.quiet += 1;
                let d = self.stmt(stmt);
                self.quiet -= 1;
                return d;
            }
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                line,
                col,
            } => {
                let vt = self.expr(value);
                if let Some(t) = ty {
                    self.check_type_names(t, *line, *col);
                }
                let declared = ty.as_ref().map(|t| self.type_expr(t));
                if let Some(d) = &declared {
                    self.check_fits(&vt, d, value, name);
                }
                if *mutable {
                    // let! は代入を追う。今の型は入れた値の型（注釈と合う所だけ）、崩すときは注釈の型に戻す。
                    // 関数の中から代入されるものは、いつ変わるか分からないので注釈の型のまま
                    let d = declared.unwrap_or(Ty::Any);
                    let now = if self.closure_assigned.contains(name) || !self.fits(&vt, &d) {
                        d.clone()
                    } else {
                        self.meet(&vt, &d)
                    };
                    self.frames.last_mut().unwrap().vars.insert(
                        name.clone(),
                        Var {
                            ty: now,
                            mutable: true,
                            decl: Some(d),
                        },
                    );
                } else {
                    let t = declared.unwrap_or(vt.clone());
                    self.bind(name, t, false);
                }
                return vt.is_never();
            }
            Stmt::Assign { name, value, line, col } => {
                let vt = self.expr(value);
                let mut found: Option<Var> = None;
                // ブロックの中で後から `let` する名前に、その前で代入すると、実行時は外の変数に入る。
                // そのブロック（入れ子なら一番外側）の外で、外の変数を注釈の型に戻す
                let mut later: Option<usize> = None;
                for (i, f) in self.frames.iter().enumerate().rev() {
                    if let Some(v) = f.vars.get(name) {
                        found = Some(v.clone());
                        break;
                    }
                    // 入れ子で何重にも後から let! するなら、一番外側のブロックの外まで戻す
                    if f.declared.contains(name) {
                        later = Some(i);
                    }
                }
                if let (Some(j), Some(v)) = (later, &found) {
                    if v.mutable {
                        let d = v.decl.clone().unwrap_or(Ty::Any);
                        self.check_fits(&vt, &d, value, name);
                        let outer = &mut self.frames[j - 1];
                        outer.vars.insert(
                            name.clone(),
                            Var {
                                ty: d.clone(),
                                mutable: true,
                                decl: Some(d),
                            },
                        );
                        outer.assigned.insert(name.clone());
                        return vt.is_never();
                    }
                } else if later.is_some() {
                    return vt.is_never();
                }
                match found {
                    Some(v) if !v.mutable => {
                        let d = Diagnostic::new(Code::LetReassign, *line, *col, name.chars().count()).arg(name);
                        self.report(d);
                    }
                    Some(v) => {
                        let d = v.decl.clone().unwrap_or(Ty::Any);
                        self.check_fits(&vt, &d, value, name);
                        let now = if self.fits(&vt, &d) { self.meet(&vt, &d) } else { d };
                        self.reassigned(name, now);
                    }
                    // REPL の前の入力や import した変数
                    None if self.runtime_var(name).is_some() => {
                        if let Some((_, false)) = self.runtime_var(name) {
                            let d = Diagnostic::new(Code::LetReassign, *line, *col, name.chars().count()).arg(name);
                            self.report(d);
                        }
                    }
                    // 変数がどこにもない（関数ならそれは実行時に「関数なので代入できません」と教える）
                    None => {
                        if !self.visible(name) {
                            self.undefined(name, *line, *col);
                        }
                    }
                }
                return vt.is_never();
            }
            Stmt::SetMember { recv, value, .. } => {
                let a = self.expr(recv);
                let b = self.expr(value);
                return a.is_never() || b.is_never();
            }
            Stmt::Function {
                name,
                params,
                ret,
                body,
                line,
            }
            | Stmt::Method {
                name,
                params,
                ret,
                body,
                line,
                ..
            } => {
                for p in params {
                    self.check_type_names(&p.ty, *line, 0);
                }
                if let Some(t) = ret {
                    self.check_type_names(t, *line, 0);
                }
                let ret = ret
                    .as_ref()
                    .map(|t| self.type_expr(t))
                    .filter(|t| !matches!(t, Ty::Any));
                self.enter_fn();
                self.ret_stack.push(ret.clone().map(|t| (name.clone(), t)));
                for p in params {
                    let t = self.type_expr(&p.ty);
                    self.bind(&p.name, t, false);
                }
                if matches!(s, Stmt::Method { .. }) {
                    self.bind("callNextMethod", Ty::Any, false);
                }
                let bt = self.expr(body);
                // 本体の値（最後の式）も戻り値
                if let Some(rt) = &ret {
                    self.check_fits_as(&bt, rt, result_expr(body), name, Code::ReturnMismatch);
                }
                self.ret_stack.pop();
                self.exit_fn();
            }
            Stmt::Record {
                name,
                parent,
                fields,
                line,
            } => {
                if let Some(p) = parent {
                    self.check_type_names(&TypeExpr::Named(p.clone()), *line, 0);
                }
                for f in fields {
                    self.check_type_names(&f.ty, *line, 0);
                }
                let t = match self.records.get(name) {
                    Some(Some((t, _))) => Ty::one(Atom::TypeOf(t.clone())),
                    _ => Ty::Any,
                };
                self.bind(name, t, false);
            }
            Stmt::Generic { .. } | Stmt::Import { .. } => {}
            Stmt::Expr(e) => return self.expr(e).is_never(),
        }
        false
    }

    /// vt のどの候補も d に収まるか
    fn fits(&self, vt: &Ty, d: &Ty) -> bool {
        match (vt, d) {
            (_, Ty::Any) | (Ty::Any, _) => true,
            (Ty::Union(atoms), _) => atoms.iter().all(|a| self.accepts(d, a)),
        }
    }

    /// 値の型 vt が宣言 d に収まるか。収まらない候補があれば、値の位置で報告する。
    /// subject は宣言された名前（変数名や引数名）
    fn check_fits(&mut self, vt: &Ty, d: &Ty, value: &Expr, subject: &str) {
        self.check_fits_as(vt, d, value, subject, Code::TypeMismatch);
    }

    /// `check_fits` の、型が合わないときの番号を選べる版（レコードのフィールドは C0022）
    fn check_fits_as(&mut self, vt: &Ty, d: &Ty, value: &Expr, subject: &str, code: Code) {
        let Ty::Union(atoms) = vt else { return };
        if matches!(d, Ty::Any) {
            return;
        }
        let bad: Vec<&Atom> = atoms.iter().filter(|a| !self.accepts(d, a)).collect();
        if bad.is_empty() {
            return;
        }
        let (what, len) = describe(value);
        if bad.len() == 1 && matches!(bad[0], Atom::Void) && atoms.len() > 1 && code != Code::ReturnMismatch {
            let diag = Diagnostic::new(Code::MaybeVoid, value.line, value.col, len).arg(&what);
            self.report(diag);
        } else {
            let found = ty_name(&Ty::Union(bad.into_iter().cloned().collect()));
            let diag = Diagnostic::new(code, value.line, value.col, len)
                .arg(subject)
                .arg(&ty_name(d))
                .arg(&found);
            self.report(diag);
        }
    }

    // -------------------------------------------------------------- 式

    fn expr(&mut self, e: &Expr) -> Ty {
        let tys = &self.it.types;
        match &e.kind {
            ExprKind::Void => Ty::void(),
            ExprKind::Bool(_) => Ty::one(Atom::Inst(tys.boolean.clone())),
            ExprKind::Int(_) => Ty::one(Atom::Inst(tys.integer.clone())),
            ExprKind::Float(_) => Ty::one(Atom::Inst(tys.float.clone())),
            ExprKind::Str(_) => Ty::one(Atom::Inst(tys.string.clone())),
            ExprKind::Ident(n) => match self.bare(n) {
                Some(t) => t,
                None => {
                    if !self.visible(n) {
                        self.undefined(n, e.line, e.col);
                    }
                    Ty::Any
                }
            },
            ExprKind::List(xs) => {
                let mut e = Ty::Union(vec![]);
                for x in xs {
                    let t = self.expr(x);
                    e = join(e, t);
                }
                self.list_of(e)
            }
            ExprKind::RecordLit { name, fields } => {
                let tys: Vec<Ty> = fields.iter().map(|(_, v)| self.expr(v)).collect();
                self.record_lit(name, fields, &tys, e)
            }
            ExprKind::Unary { op, expr } => {
                let t = self.expr(expr);
                match op {
                    UnOp::Not => {
                        self.boolean(&t, expr);
                        Ty::one(Atom::Inst(self.it.types.boolean.clone()))
                    }
                    UnOp::Neg => {
                        self.not_void(&t, expr);
                        num_result(self, &t, &t, BinOp::Sub)
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let a = self.expr(lhs);
                let b = self.expr(rhs);
                self.not_void(&a, lhs);
                self.not_void(&b, rhs);
                match op {
                    BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => Ty::one(Atom::Inst(self.it.types.boolean.clone())),
                    _ => num_result(self, &a, &b, *op),
                }
            }
            ExprKind::And(l, r) => {
                let a = self.expr(l);
                self.boolean(&a, l);
                // 右辺は左辺が成り立ったときだけ評価される
                let (then_n, _) = self.cond_facts(l);
                // `if x is T t && t.ok` の右辺では t が見える（if の条件のときだけだが、ここでは区別しない）
                let binds = self.cond_binds(l);
                self.push();
                self.apply_facts(&then_n);
                for (n, t) in binds {
                    self.bind(&n, t, false);
                }
                let b = self.expr(r);
                self.pop();
                self.boolean(&b, r);
                Ty::one(Atom::Inst(self.it.types.boolean.clone()))
            }
            ExprKind::Or(l, r) => {
                let a = self.expr(l);
                self.boolean(&a, l);
                let (_, else_n) = self.cond_facts(l);
                self.push();
                self.apply_facts(&else_n);
                let b = self.expr(r);
                self.pop();
                self.boolean(&b, r);
                Ty::one(Atom::Inst(self.it.types.boolean.clone()))
            }
            ExprKind::Call { callee, args } => {
                let arg_tys: Vec<Ty> = args.iter().map(|a| self.expr(a)).collect();
                match &callee.kind {
                    ExprKind::Ident(n) if self.bare(n).is_none() => {
                        if !self.visible(n) {
                            self.undefined(n, callee.line, callee.col);
                            return Ty::Any;
                        }
                        let exprs: Vec<&Expr> = args.iter().collect();
                        let t = self.call(n, &exprs, &arg_tys, e);
                        // 組み込みの error! は戻ってこない
                        if n == "error!" && self.error_is_builtin {
                            return Ty::Union(vec![]);
                        }
                        t
                    }
                    _ => {
                        let ct = self.expr(callee);
                        self.not_void(&ct, callee);
                        Ty::Any
                    }
                }
            }
            ExprKind::Member { recv, name, args, .. } => {
                let mut exprs: Vec<&Expr> = vec![recv];
                exprs.extend(args.iter());
                let tys: Vec<Ty> = exprs.iter().map(|a| self.expr(a)).collect();
                if !self.visible_func(name) {
                    // `x.f` は関数の名前空間だけを見る
                    let sugg = self.suggest(name, self.func_names());
                    let mut d = Diagnostic::new(Code::Undefined, e.line, e.col, 1).arg(name);
                    if let Some(s) = sugg {
                        d = d.arg(&s);
                    }
                    self.report(d);
                    return Ty::Any;
                }
                self.call(name, &exprs, &tys, e)
            }
            ExprKind::Index { target, index } => {
                let t = self.expr(target);
                self.not_void(&t, target);
                let idx = self.expr(index);
                self.not_void(&idx, index);
                // 範囲外は実行時のエラーなので、値は要素の型（void は足さない）
                self.elem_of(&t, true)
            }
            ExprKind::With { target, fields } => {
                let t = self.expr(target);
                self.not_void(&t, target);
                for (_, v) in fields {
                    self.expr(v);
                }
                t
            }
            ExprKind::Is { expr, pat } => {
                let t = self.expr(expr);
                let key: *const Expr = &**expr;
                self.is_subject.insert(key, t);
                self.pattern_type_names(pat, e.line, e.col);
                self.pattern_exprs(pat);
                Ty::one(Atom::Inst(self.it.types.boolean.clone()))
            }
            ExprKind::If { cond, then, els } => self.if_expr(cond, then, els.as_deref()),
            ExprKind::Block(stmts, tail) => self.block(stmts, tail.as_deref(), true),
            ExprKind::Lambda { params, body } => {
                for p in params {
                    self.check_type_names(&p.ty, e.line, e.col);
                }
                self.enter_fn();
                // ラムダの中の `return` はラムダから抜けるだけ（外の関数の戻り値ではない）
                self.ret_stack.push(None);
                for p in params {
                    let t = self.type_expr(&p.ty);
                    self.bind(&p.name, t, false);
                }
                self.expr(body);
                self.ret_stack.pop();
                self.exit_fn();
                Ty::one(Atom::Inst(self.it.types.function.clone()))
            }
            ExprKind::For { var, iter, body } => {
                let t = self.expr(iter);
                self.not_void(&t, iter);
                // 本体は何度も回るので、本体で代入する let! は最初から注釈の型に戻す
                self.push();
                self.widen_assigned_in(body);
                let e = self.elem_of(&t, true);
                self.bind(var, e, false);
                self.expr(body);
                self.pop();
                Ty::void()
            }
            ExprKind::While { cond, body } => {
                self.push();
                self.widen_assigned_in(cond);
                self.widen_assigned_in(body);
                let t = self.expr(cond);
                self.boolean(&t, cond);
                // 本体は条件が成り立ったときだけ動く
                let (then_n, _) = self.cond_facts(cond);
                let binds = self.cond_binds(cond);
                self.push();
                self.apply_facts(&then_n);
                for (n, t) in binds {
                    self.bind(&n, t, false);
                }
                self.expr(body);
                self.pop();
                self.pop();
                // 抜けた後は条件が成り立たない（`while x is void { x = ...; }` の後ろでは x は void でない）
                let (_, else_n) = self.cond_facts(cond);
                self.apply_facts(&else_n);
                Ty::void()
            }
            ExprKind::Return(value) => {
                let vt = match value {
                    Some(v) => self.expr(v),
                    None => Ty::void(),
                };
                if let Some(Some((name, rt))) = self.ret_stack.last().cloned() {
                    let at = value.as_deref().unwrap_or(e);
                    self.check_fits_as(&vt, &rt, at, &name, Code::ReturnMismatch);
                }
                if self.fn_depth == 0 {
                    let d = Diagnostic::new(Code::ReturnOutside, e.line, e.col, "return".len());
                    self.report(d);
                }
                Ty::Union(vec![])
            }
        }
    }

    /// `if`。式の検査から切り出してある（`expr` のスタックを小さく保つため。検査は深く再帰する）
    #[inline(never)]
    fn if_expr(&mut self, cond: &Expr, then: &Expr, els: Option<&Expr>) -> Ty {
        let ct = self.expr(cond);
        self.boolean(&ct, cond);
        let (then_n, else_n) = self.cond_facts(cond);
        let binds = self.cond_binds(cond);
        let bound: HashSet<String> = binds.iter().map(|(n, _)| n.clone()).collect();
        // 後ろで型を決め直す名前：条件で絞った変数と、どちらかの枝で代入した let!
        let mut names: Vec<String> = then_n.iter().chain(else_n.iter()).map(|(n, _)| n.clone()).collect();

        self.push();
        self.apply_facts(&then_n);
        for (n, t) in binds {
            self.bind(&n, t, false);
        }
        let a = self.expr(then);
        let then_frame = self.frames.pop().unwrap();

        self.push();
        self.apply_facts(&else_n);
        let b = match els {
            Some(x) => self.expr(x),
            None => Ty::void(),
        };
        let else_frame = self.frames.pop().unwrap();

        for f in [&then_frame, &else_frame] {
            names.extend(f.assigned.iter().filter(|n| !f.declared.contains(*n)).cloned());
        }
        names.sort();
        names.dedup();
        // 抜けずに `if` の後ろへ進む枝だけを合わせる（`if x is void { return ...; }` の後ろでは x は void でない）
        let mut live: Vec<&Frame> = vec![];
        if !a.is_never() {
            live.push(&then_frame);
        }
        if !b.is_never() {
            live.push(&else_frame);
        }
        if !live.is_empty() {
            for n in names {
                let Some(v) = self.var(&n).cloned() else {
                    if bound.contains(&n) {
                        continue;
                    }
                    // REPL の前の入力などの変数は、抜ける枝があるときだけ絞る
                    if live.len() == 1
                        && let Some(t) = live[0].vars.get(&n)
                        && !t.mutable
                    {
                        self.bind(&n, t.ty.clone(), false);
                    }
                    continue;
                };
                let mut t: Option<Ty> = None;
                for f in &live {
                    // then の `is T n` の n は別の変数なので、外の n は if の前の型のまま
                    let own = if bound.contains(&n) && std::ptr::eq(*f, &then_frame) {
                        None
                    } else {
                        f.vars.get(&n)
                    };
                    let ft = own.map(|x| x.ty.clone()).unwrap_or_else(|| v.ty.clone());
                    t = Some(match t {
                        None => ft,
                        Some(prev) => join(prev, ft),
                    });
                }
                let t = t.unwrap();
                if v.mutable {
                    self.reassigned(&n, t);
                } else {
                    self.bind(&n, t, false);
                }
            }
        }
        join(a, b)
    }

    fn pattern_exprs(&mut self, p: &Pattern) {
        match p {
            Pattern::Literal(e) => {
                self.expr(e);
            }
            Pattern::Type { fields: Some(fs), .. } => {
                for (_, sub) in fs {
                    self.pattern_exprs(sub);
                }
            }
            Pattern::List { items, .. } => {
                for i in items {
                    self.pattern_exprs(i);
                }
            }
            _ => {}
        }
    }

    /// 条件には Boolean だけ（C0010）
    fn boolean(&mut self, t: &Ty, e: &Expr) {
        let Ty::Union(xs) = t else { return };
        let b = &self.it.types.boolean;
        if xs
            .iter()
            .all(|a| matches!(a, Atom::Unknown) || matches!(a, Atom::Inst(x) if Rc::ptr_eq(x, b)))
        {
            return;
        }
        let d = Diagnostic::new(Code::NonBooleanCondition, e.line, e.col, 1).arg(&ty_name(t));
        self.report(d);
    }

    /// 演算子や `for` の対象は void ではいけない
    fn not_void(&mut self, t: &Ty, e: &Expr) {
        if t.has_void() {
            let what = describe(e);
            let d = Diagnostic::new(Code::MaybeVoid, e.line, e.col, what.1).arg(&what.0);
            self.report(d);
        }
    }

    /// 名前 `name` の関数を、引数の型で呼ぶ
    fn call(&mut self, name: &str, exprs: &[&Expr], tys: &[Ty], at: &Expr) -> Ty {
        if tys.iter().any(|t| t.is_never()) {
            return Ty::Any;
        }
        let Some(info) = self.fns.get(name) else {
            // 実行時のグローバルだけにある関数（REPL）や、組み込みのネイティブ関数
            return match self.it.globals.lookup_func(name) {
                Some(Value::Generic(g)) => {
                    let ms = self.runtime_methods(name, &g).unwrap_or_default();
                    self.call_generic(name, &ms, exprs, tys, at)
                }
                // import した function：引数の数と注釈（実行時に確かめるもの）を見る
                Some(Value::Closure(c)) => {
                    if c.params.len() != tys.len() {
                        let d = Diagnostic::new(Code::Arity, at.line, at.col, 1)
                            .arg(name)
                            .arg(&c.params.len().to_string())
                            .arg(&tys.len().to_string());
                        self.report(d);
                        return Ty::Any;
                    }
                    for (i, (s, t)) in c.checks.iter().zip(tys).enumerate() {
                        let p = self.ty_of_spec(s);
                        self.check_fits(t, &p, exprs[i], &c.params[i].name);
                    }
                    c.ret.iter().map(|s| self.ty_of_spec(s)).reduce(join).unwrap_or(Ty::Any)
                }
                _ => Ty::Any,
            };
        };
        match info {
            FnInfo::Unknown => Ty::Any,
            FnInfo::Function(params, ret) => {
                let params = params.clone();
                let ret = ret.clone();
                if params.len() != tys.len() {
                    let d = Diagnostic::new(Code::Arity, at.line, at.col, 1)
                        .arg(name)
                        .arg(&params.len().to_string())
                        .arg(&tys.len().to_string());
                    self.report(d);
                    return Ty::Any;
                }
                for (i, ((pname, p), t)) in params.iter().zip(tys).enumerate() {
                    self.check_fits(t, p, exprs[i], pname);
                }
                ret
            }
            FnInfo::Generic(ms) => {
                // 借用を外すため、いったん作り直す
                let ms: Vec<SMethod> = ms
                    .iter()
                    .map(|m| SMethod {
                        specs: m.specs.clone(),
                        variadic: m.variadic,
                        ret: m.ret.clone(),
                        list_rule: m.list_rule,
                    })
                    .collect();
                self.call_generic(name, &ms, exprs, tys, at)
            }
        }
    }

    fn call_generic(&mut self, name: &str, ms: &[SMethod], exprs: &[&Expr], tys: &[Ty], at: &Expr) -> Ty {
        let any_possible = |c: &Self, args: &[Ty]| ms.iter().any(|m| c.possible(m, args));
        if !any_possible(self, tys) {
            // 必ず void の引数があって、それが原因なら「void です」と言う
            for (i, t) in tys.iter().enumerate() {
                if let Ty::Union(xs) = t
                    && xs.len() == 1
                    && matches!(xs[0], Atom::Void)
                {
                    {
                        let mut other = tys.to_vec();
                        other[i] = Ty::Any;
                        if any_possible(self, &other) {
                            let (what, len) = describe(exprs[i]);
                            let d = Diagnostic::new(Code::MaybeVoid, exprs[i].line, exprs[i].col, len).arg(&what);
                            self.report(d);
                            return Ty::Any;
                        }
                    }
                }
            }
            let sig = format!("{}({})", name, tys.iter().map(ty_name).collect::<Vec<_>>().join(", "));
            let d = Diagnostic::new(Code::NoMethod, at.line, at.col, 1).arg(&sig);
            self.report(d);
            return Ty::Any;
        }
        // union の引数は、どの候補でも通らなければならない
        for i in 0..tys.len() {
            let Ty::Union(xs) = &tys[i] else { continue };
            if xs.len() < 2 {
                continue;
            }
            for a in xs {
                let mut one = tys.to_vec();
                one[i] = Ty::one(a.clone());
                if any_possible(self, &one) {
                    continue;
                }
                let what = describe(exprs[i]);
                let d = if matches!(a, Atom::Void) {
                    Diagnostic::new(Code::MaybeVoid, exprs[i].line, exprs[i].col, what.1).arg(&what.0)
                } else {
                    let sig = format!("{}({})", name, one.iter().map(ty_name).collect::<Vec<_>>().join(", "));
                    Diagnostic::new(Code::NoMethod, at.line, at.col, 1).arg(&sig)
                };
                self.report(d);
                return Ty::Any;
            }
        }
        // 組み込みのリスト関数（当てはまりうるのが全部同じ規則のとき）は、要素の型から決める
        let rules: Vec<Option<ListRule>> = ms
            .iter()
            .filter(|m| self.possible(m, tys))
            .map(|m| m.list_rule)
            .collect();
        if let Some(Some(r)) = rules.first()
            && rules.iter().all(|x| *x == Some(*r))
            && !tys.is_empty()
        {
            let e = self.elem_of(&tys[0], false);
            return match r {
                ListRule::Same => self.list_of(e),
                ListRule::Push => match tys.get(1) {
                    Some(t) if !matches!(e, Ty::Any) => self.list_of(join(e, t.clone())),
                    _ => self.list_of(Ty::Any),
                },
                // 要素の型が分からないなら黙る（`_ | void` にすると、今まで通っていたものが止まる）
                ListRule::ElemOrVoid => match e {
                    Ty::Any => Ty::Any,
                    e => join(e, Ty::void()),
                },
            };
        }
        // 戻り値：当てはまりうるメソッドの戻り値の型（アクセサのフィールドの型、注釈）を合わせる。
        // 一つでも分からないものがあれば分からない
        let mut ret = Ty::Union(vec![]);
        for m in ms.iter().filter(|m| self.possible(m, tys)) {
            match &m.ret {
                Some(t) => ret = join(ret, t.clone()),
                None => return Ty::Any,
            }
        }
        ret
    }

    // -------------------------------------------------------------- 未定義の名前

    /// 裸の名前（変数か関数）がどこかで定義されているか。
    /// スコープの中で後から `let` する名前も、中の関数から後で見えることがあるので含める
    fn visible(&self, n: &str) -> bool {
        self.frames
            .iter()
            .any(|f| f.vars.contains_key(n) || f.funcs.contains(n) || f.declared.contains(n))
            || self.it.globals.lookup(n).is_some()
    }

    /// `x.f` の `f`：関数の名前空間だけを見る
    fn visible_func(&self, n: &str) -> bool {
        self.frames.iter().any(|f| f.funcs.contains(n)) || self.it.globals.lookup_func(n).is_some()
    }

    /// 型の名前。レコードはプログラム全体から名前で集めてあるので、定義の場所や順番は見ない
    fn visible_type(&self, n: &str) -> bool {
        self.record_defs.contains_key(n)
            || self
                .frames
                .iter()
                .any(|f| f.vars.contains_key(n) || f.declared.contains(n))
            || self.it.globals.lookup(n).is_some()
    }

    fn undefined(&mut self, name: &str, line: u32, col: u32) {
        if self.quiet > 0 {
            return;
        }
        let sugg = self.suggest(name, self.var_and_func_names());
        self.report_undefined(name, sugg, line, col);
    }

    fn report_undefined(&mut self, name: &str, sugg: Option<String>, line: u32, col: u32) {
        let mut d = Diagnostic::new(Code::Undefined, line, col, name.chars().count()).arg(name);
        if let Some(s) = sugg {
            d = d.arg(&s);
        }
        self.report(d);
    }

    /// 型注釈の中の型の名前が定義されているか（`List[T]` の `T` は実行時にも見ないので見ない）
    fn check_type_names(&mut self, t: &TypeExpr, line: u32, col: u32) {
        match t {
            TypeExpr::Any | TypeExpr::Void => {}
            TypeExpr::Named(n) => {
                if !self.visible_type(n) && self.quiet == 0 {
                    let sugg = self.suggest(n, self.type_names());
                    self.report_undefined(n, sugg, line, col);
                }
            }
            TypeExpr::Apply(n, args) if n == "Type" => {
                for a in args {
                    self.check_type_names(a, line, col);
                }
            }
            TypeExpr::Apply(n, _) => self.check_type_names(&TypeExpr::Named(n.clone()), line, col),
            TypeExpr::Union(alts) => {
                for a in alts {
                    self.check_type_names(a, line, col);
                }
            }
        }
    }

    fn pattern_type_names(&mut self, p: &Pattern, line: u32, col: u32) {
        match p {
            Pattern::Type { ty, fields, .. } => {
                self.check_type_names(ty, line, col);
                for (_, sub) in fields.iter().flatten() {
                    self.pattern_type_names(sub, line, col);
                }
            }
            Pattern::List { items, .. } => {
                for i in items {
                    self.pattern_type_names(i, line, col);
                }
            }
            _ => {}
        }
    }

    /// 見えている名前を、外側のスコープ（REPL のグローバル、import、prelude）まで集める
    fn scope_names(&self, vars: bool, funcs: bool) -> Vec<String> {
        let mut out = vec![];
        for f in &self.frames {
            if vars {
                out.extend(f.vars.keys().cloned());
                out.extend(f.declared.iter().cloned());
            }
            if funcs {
                out.extend(f.funcs.iter().cloned());
            }
        }
        let mut scope = Some(self.it.globals.clone());
        while let Some(s) = scope {
            if vars {
                out.extend(s.vars.borrow().keys().cloned());
            }
            if funcs {
                out.extend(s.funcs.borrow().keys().cloned());
            }
            scope = s.parent.clone();
        }
        out
    }

    fn var_and_func_names(&self) -> Vec<String> {
        self.scope_names(true, true)
    }

    fn func_names(&self) -> Vec<String> {
        self.scope_names(false, true)
    }

    fn type_names(&self) -> Vec<String> {
        let mut out: Vec<String> = self.record_defs.keys().cloned().collect();
        let mut scope = Some(self.it.globals.clone());
        while let Some(s) = scope {
            for (n, b) in s.vars.borrow().iter() {
                if matches!(b.value, Value::Type(_)) {
                    out.push(n.clone());
                }
            }
            scope = s.parent.clone();
        }
        out
    }

    /// 打ち間違いらしい近い名前を一つ（なければ None）
    fn suggest(&self, name: &str, cands: Vec<String>) -> Option<String> {
        suggest(name, cands)
    }

    // -------------------------------------------------------------- レコードリテラル

    /// レコードの省略できるフィールド（`?wings`）の名前。親のものも含む
    fn optional_fields(&self, name: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        let mut cur = Some(name.to_string());
        let mut seen = 0;
        while let Some(n) = cur.take() {
            seen += 1;
            if seen > 64 {
                break;
            }
            match self.record_defs.get(&n) {
                Some(Some(d)) => {
                    out.extend(d.fields.iter().filter(|p| p.optional).map(|p| p.name.clone()));
                    cur = d.parent.clone();
                }
                Some(None) => break,
                None => {
                    if let Some(t) = self.named(&n)
                        && let Some(fs) = &t.fields
                    {
                        for (f, o) in fs.iter().zip(&t.optional) {
                            if *o {
                                out.insert(f.clone());
                            }
                        }
                    }
                    break;
                }
            }
        }
        out
    }

    /// `T { f: v, ... }`：フィールドの過不足と、値の型を見る。型が分からないレコードは黙る
    fn record_lit(&mut self, name: &str, fields: &[(String, Expr)], tys: &[Ty], e: &Expr) -> Ty {
        let optional = self.optional_fields(name);
        // レコードはプログラム全体から名前で集めてあるので、ここから見えない所（別の関数の中など）の
        // 定義かもしれない。外側に同じ名前の型（import したレコードなど）があるかもしれないので黙る
        let lexical = self.frames.iter().any(|f| f.declared.contains(name));
        let (ty, defs): RecordTy = match self.records.get(name) {
            Some(Some(_)) if !lexical => {
                // 外側にも同じ名前が無いと分かれば、実行時に「型はありません」になる
                if !self.frames.iter().any(|f| f.vars.contains_key(name))
                    && self.it.globals.lookup(name).is_none()
                    && self.quiet == 0
                {
                    let sugg = self.suggest(name, self.type_names());
                    self.report_undefined(name, sugg, e.line, e.col);
                }
                return Ty::Any;
            }
            Some(Some(r)) => r.clone(),
            // 同じ名前のレコードが二つあるなど
            Some(None) => return Ty::Any,
            // import したレコード（と REPL で前に定義したレコード）は実行時の型
            None => match self.named(name) {
                Some(t) => match &t.fields {
                    Some(names) => {
                        let defs = names
                            .iter()
                            .enumerate()
                            .map(|(i, n)| (n.clone(), self.field_ty(&t, i)))
                            .collect();
                        (t.clone(), defs)
                    }
                    // 組み込みの型など（実行時に「レコードではない」と教える）
                    None => return Ty::Any,
                },
                None => {
                    if !self.visible_type(name) && self.quiet == 0 {
                        let sugg = self.suggest(name, self.type_names());
                        self.report_undefined(name, sugg, e.line, e.col);
                    }
                    return Ty::Any;
                }
            },
        };
        let len = name.chars().count();
        for (f, _) in fields {
            if !defs.iter().any(|(n, _)| n == f) {
                let sugg = suggest(f, defs.iter().map(|(n, _)| n.clone()).collect());
                let mut d = Diagnostic::new(Code::UnknownField, e.line, e.col, len).arg(name).arg(f);
                if let Some(s) = sugg {
                    d = d.arg(&s);
                }
                self.report(d);
            }
        }
        let missing: Vec<String> = defs
            .iter()
            .filter(|(n, _)| !optional.contains(n) && !fields.iter().any(|(f, _)| f == n))
            .map(|(n, _)| format!("`{}`", n))
            .collect();
        if !missing.is_empty() {
            let d = Diagnostic::new(Code::MissingField, e.line, e.col, len)
                .arg(name)
                .arg(&missing.join(", "));
            self.report(d);
        }
        for ((f, v), t) in fields.iter().zip(tys) {
            if let Some((_, ft)) = defs.iter().find(|(n, _)| n == f) {
                let ft = ft.clone();
                self.check_fits_as(t, &ft, v, &format!("{}.{}", name, f), Code::FieldTypeMismatch);
            }
        }
        Ty::one(Atom::Inst(ty))
    }

    // -------------------------------------------------------------- 絞り込み

    /// 条件が成り立つとき / 成り立たないときに分かる、変数の型
    fn cond_facts(&mut self, e: &Expr) -> (Facts, Facts) {
        match &e.kind {
            ExprKind::Is { expr, pat } => {
                let ExprKind::Ident(n) = &expr.kind else {
                    return (vec![], vec![]);
                };
                let Some(t) = self.narrowable(n) else {
                    return (vec![], vec![]);
                };
                match pat {
                    Pattern::Void => (
                        vec![(n.clone(), Ty::void())],
                        vec![(n.clone(), self.minus(&t, &Ty::void()))],
                    ),
                    Pattern::Type { ty, fields, .. } => {
                        let p = self.pattern_ty(ty);
                        let then = self.meet(&t, &p);
                        if fields.is_none() {
                            (vec![(n.clone(), then)], vec![(n.clone(), self.minus(&t, &p))])
                        } else {
                            (vec![(n.clone(), then)], vec![])
                        }
                    }
                    _ => (vec![], vec![]),
                }
            }
            // void?(x)・x.void?・x.void?() は x is void と同じ
            ExprKind::Call { callee, args } if args.len() == 1 => match (&callee.kind, &args[0].kind) {
                (ExprKind::Ident(f), ExprKind::Ident(n)) if f == "void?" && self.bare(f).is_none() => {
                    self.void_facts(n)
                }
                _ => (vec![], vec![]),
            },
            ExprKind::Member { recv, name, args, .. } if name == "void?" && args.is_empty() => match &recv.kind {
                ExprKind::Ident(n) => self.void_facts(n),
                _ => (vec![], vec![]),
            },
            ExprKind::Unary { op: UnOp::Not, expr } => {
                let (a, b) = self.cond_facts(expr);
                (b, a)
            }
            ExprKind::And(l, r) => {
                let (lt, _) = self.cond_facts(l);
                self.push();
                self.apply_facts(&lt);
                let (rt, _) = self.cond_facts(r);
                self.pop();
                // 右辺で代入した let! には、左辺で分かったことはもう効かない
                (merge_facts(without_assigned_in(lt, r), rt), vec![])
            }
            ExprKind::Or(l, r) => {
                let (_, le) = self.cond_facts(l);
                self.push();
                self.apply_facts(&le);
                let (_, re) = self.cond_facts(r);
                self.pop();
                (vec![], merge_facts(without_assigned_in(le, r), re))
            }
            _ => (vec![], vec![]),
        }
    }

    /// `void?` で x を確かめたときの事実。利用者が `void?` にメソッドを足していたら絞らない
    fn void_facts(&self, n: &str) -> (Facts, Facts) {
        if !self.void_pred_is_builtin {
            return (vec![], vec![]);
        }
        match self.narrowable(n) {
            Some(t) => (
                vec![(n.to_string(), Ty::void())],
                vec![(n.to_string(), self.minus(&t, &Ty::void()))],
            ),
            _ => (vec![], vec![]),
        }
    }

    /// `if` の条件の `is` が束縛する名前（実行時と同じく、`is` と `&&` のつながりだけ）
    fn cond_binds(&mut self, e: &Expr) -> Vec<(String, Ty)> {
        match &e.kind {
            ExprKind::Is { expr, pat } => {
                // 条件はすでに一度検査してあるので、そのときの型を使う（検査し直すと入れ子で指数的に遅くなる）
                let key: *const Expr = &**expr;
                let t = match self.is_subject.get(&key) {
                    Some(t) => t.clone(),
                    None => self.expr_ty_quiet(expr),
                };
                let mut out = vec![];
                self.pattern_binds(pat, &t, &mut out);
                out
            }
            ExprKind::And(l, r) => {
                let mut out = self.cond_binds(l);
                let (lt, _) = self.cond_facts(l);
                self.push();
                self.apply_facts(&lt);
                for (n, t) in &out {
                    self.bind(n, t.clone(), false);
                }
                out.extend(self.cond_binds(r));
                self.pop();
                out
            }
            _ => vec![],
        }
    }

    /// 報告せずに型だけ知りたいとき（条件はすでに一度検査してある）
    fn expr_ty_quiet(&mut self, e: &Expr) -> Ty {
        self.quiet += 1;
        let t = self.expr(e);
        self.quiet -= 1;
        t
    }

    fn pattern_binds(&self, p: &Pattern, t: &Ty, out: &mut Vec<(String, Ty)>) {
        match p {
            Pattern::Bind(n) => out.push((n.clone(), t.clone())),
            Pattern::Type { ty, bind, fields } => {
                let pt = self.pattern_ty(ty);
                let narrowed = self.meet(t, &pt);
                if let Some(fs) = fields {
                    let field_tys = match &pt {
                        Ty::Union(xs) if xs.len() == 1 => match &xs[0] {
                            Atom::Inst(r) => match self.records.get(&r.name) {
                                Some(Some((rt, f))) if Rc::ptr_eq(rt, r) => Some(f.clone()),
                                _ => r.fields.as_ref().map(|names| {
                                    names
                                        .iter()
                                        .enumerate()
                                        .map(|(i, n)| (n.clone(), self.field_ty(r, i)))
                                        .collect()
                                }),
                            },
                            _ => None,
                        },
                        _ => None,
                    };
                    for (f, sub) in fs {
                        let ft = field_tys
                            .as_ref()
                            .and_then(|v| v.iter().find(|(n, _)| n == f).map(|x| x.1.clone()))
                            .unwrap_or(Ty::Any);
                        self.pattern_binds(sub, &ft, out);
                    }
                }
                if let Some(b) = bind {
                    out.push((b.clone(), narrowed));
                }
            }
            Pattern::List { items, rest } => {
                let e = self.elem_of(t, false);
                for i in items {
                    self.pattern_binds(i, &e, out);
                }
                if let Some(r) = rest {
                    out.push((r.clone(), self.list_of(e)));
                }
            }
            _ => {}
        }
    }

    fn apply_facts(&mut self, facts: &[(String, Ty)]) {
        for (n, t) in facts {
            match self.var(n).cloned() {
                // let! は絞っても let! のまま（代入できる・崩すときの型を持つ）
                Some(v) if v.mutable => {
                    self.frames.last_mut().unwrap().vars.insert(
                        n.clone(),
                        Var {
                            ty: t.clone(),
                            mutable: true,
                            decl: v.decl,
                        },
                    );
                }
                _ => self.bind(n, t.clone(), false),
            }
        }
    }

    /// 式の中で代入する let! を、今のフレームで注釈の型に戻す（ループの本体用）
    fn widen_assigned_in(&mut self, e: &Expr) {
        let mut names = HashSet::new();
        assigned_names(e, &mut names);
        for n in names {
            self.widen(&n);
        }
    }

    /// t のうち p に当てはまるもの
    fn meet(&self, t: &Ty, p: &Ty) -> Ty {
        match (t, p) {
            (_, Ty::Any) => t.clone(),
            (Ty::Any, _) => p.clone(),
            (Ty::Union(ts), Ty::Union(ps)) => {
                let mut out = Ty::Union(vec![]);
                for a in ts {
                    for b in ps {
                        if !self.atom_compat(a, b) {
                            continue;
                        }
                        // 狭いほうを残す
                        let narrower =
                            match (a, b) {
                                (Atom::Inst(x), Atom::Inst(y)) | (Atom::TypeOf(x), Atom::TypeOf(y)) => {
                                    if self.sub(x, y) { a.clone() } else { b.clone() }
                                }
                                (Atom::Void, _) => a.clone(),
                                // 要素の型が分かっている方を残す
                                (Atom::List(x), Atom::List(_)) => {
                                    if matches!(**x, Ty::Any) {
                                        b.clone()
                                    } else {
                                        a.clone()
                                    }
                                }
                                (Atom::List(_), _) => a.clone(),
                                _ => b.clone(),
                            };
                        out = join(out, Ty::one(narrower));
                    }
                }
                out
            }
        }
    }

    /// t から p に必ず当てはまるものを除く
    fn minus(&self, t: &Ty, p: &Ty) -> Ty {
        match (t, p) {
            (Ty::Any, _) | (_, Ty::Any) => t.clone(),
            (Ty::Union(ts), Ty::Union(ps)) => Ty::Union(
                ts.iter()
                    .filter(|a| {
                        !ps.iter().any(|b| match (a, b) {
                            (Atom::Void, Atom::Void) => true,
                            (Atom::Inst(x), Atom::Inst(y)) | (Atom::TypeOf(x), Atom::TypeOf(y)) => self.sub(x, y),
                            (Atom::List(x), Atom::List(y)) => self.fits(x, y),
                            (Atom::List(_), Atom::Inst(y)) => self.sub(&self.it.types.list, y),
                            _ => false,
                        })
                    })
                    .cloned()
                    .collect(),
            ),
        }
    }
}

/// 打ち間違いらしい近い名前を一つ。並べ替え一つ（`cuont` → `count`）も一歩と数える。
/// 短い名前は一文字違いまで、それより長い名前は二文字違いまで
fn suggest(name: &str, mut cands: Vec<String>) -> Option<String> {
    let a: Vec<char> = name.chars().collect();
    // 2 文字以下の名前は、どの短い名前とも近くなるので当てずっぽうになる
    if a.len() <= 2 {
        return None;
    }
    let limit = if a.len() <= 4 { 1 } else { 2 };
    cands.sort();
    cands.dedup();
    let mut best: Option<(usize, String)> = None;
    for c in cands {
        if c == name || crate::macros::strip_marks_in(&c) != c {
            continue;
        }
        let b: Vec<char> = c.chars().collect();
        if a.len().abs_diff(b.len()) > limit {
            continue;
        }
        let d = osa_distance(&a, &b);
        if d <= limit && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c)
}

/// 編集距離（隣り合う二文字の入れ替えも一歩）
fn osa_distance(a: &[char], b: &[char]) -> usize {
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, v) in d[0].iter_mut().enumerate() {
        *v = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[n][m]
}

fn merge_facts(mut a: Vec<(String, Ty)>, b: Vec<(String, Ty)>) -> Vec<(String, Ty)> {
    // 後のほうが狭い（前の事実を踏まえて求めた）ので、同じ名前は上書きする
    for (n, t) in b {
        a.retain(|(m, _)| m != &n);
        a.push((n, t));
    }
    a
}

/// 関数の本体の値を決める式（ブロックの最後の式をたどる）。戻り値の型が合わないときの報告の位置
fn result_expr(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Block(_, Some(t)) => result_expr(t),
        _ => e,
    }
}

fn unwrap_unchecked(s: &Stmt) -> &Stmt {
    match s {
        Stmt::Unchecked { stmt, .. } | Stmt::Export { stmt, .. } => unwrap_unchecked(stmt),
        other => other,
    }
}

/// 数の演算の結果の型（分かる所だけ）
fn num_result(c: &Checker, a: &Ty, b: &Ty, op: BinOp) -> Ty {
    let t = &c.it.types;
    let single = |x: &Ty| match x {
        Ty::Union(xs) if xs.len() == 1 => match &xs[0] {
            Atom::Inst(i) => Some(i.clone()),
            _ => None,
        },
        _ => None,
    };
    match (single(a), single(b)) {
        (Some(x), Some(y)) if Rc::ptr_eq(&x, &t.integer) && Rc::ptr_eq(&y, &t.integer) => match op {
            BinOp::Div => Ty::Any, // Integer か Rational
            _ => Ty::one(Atom::Inst(t.integer.clone())),
        },
        (Some(x), Some(y)) if Rc::ptr_eq(&x, &t.string) && Rc::ptr_eq(&y, &t.string) && op == BinOp::Add => {
            Ty::one(Atom::Inst(t.string.clone()))
        }
        (Some(x), Some(y)) if Rc::ptr_eq(&x, &t.float) || Rc::ptr_eq(&y, &t.float) => {
            let num = |z: &Rc<TypeInfo>| z.is_subtype_of(&t.number);
            if num(&x) && num(&y) {
                Ty::one(Atom::Inst(t.float.clone()))
            } else {
                Ty::Any
            }
        }
        _ => Ty::Any,
    }
}

/// 診断に出す式の説明（コード風の短い形）と、下線の長さ
fn describe(e: &Expr) -> (String, usize) {
    fn go(e: &Expr, depth: usize) -> String {
        if depth > 3 {
            return "…".into();
        }
        match &e.kind {
            ExprKind::Ident(n) => crate::macros::strip_marks_in(n),
            ExprKind::Member { recv, name, call, .. } => {
                format!("{}.{}{}", go(recv, depth + 1), name, if *call { "(…)" } else { "" })
            }
            ExprKind::Call { callee, .. } => format!("{}(…)", go(callee, depth + 1)),
            ExprKind::Index { target, .. } => format!("{}[…]", go(target, depth + 1)),
            ExprKind::If { .. } => "if …".into(),
            ExprKind::Block(..) => "{ … }".into(),
            ExprKind::Void => "void".into(),
            _ => "…".into(),
        }
    }
    let s = go(e, 0);
    let n = match &e.kind {
        ExprKind::Ident(_) => s.chars().count(),
        _ => 1,
    };
    (s, n)
}

// ------------------------------------------------------------------ 下調べの訪問者

struct Collector<'c> {
    records: &'c mut HashMap<String, Option<RecordDef>>,
    methods: &'c mut HashMap<String, Vec<MethodDef>>,
    functions: &'c mut HashMap<String, Vec<FunctionDef>>,
    generics: &'c mut HashSet<String>,
}

impl Collector<'_> {
    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Unchecked { stmt, .. } | Stmt::Export { stmt, .. } => self.stmt(stmt),
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => self.expr(value),
            Stmt::SetMember { recv, value, .. } => {
                self.expr(recv);
                self.expr(value);
            }
            Stmt::Function {
                name,
                params,
                ret,
                body,
                ..
            } => {
                self.functions
                    .entry(name.clone())
                    .or_default()
                    .push((params.clone(), ret.clone()));
                self.expr(body);
            }
            Stmt::Generic { name, .. } => {
                self.generics.insert(name.clone());
            }
            Stmt::Method {
                name,
                qualifier,
                params,
                ret,
                body,
                ..
            } => {
                self.methods
                    .entry(name.clone())
                    .or_default()
                    .push((params.clone(), qualifier.clone(), ret.clone()));
                self.expr(body);
            }
            Stmt::Record {
                name, parent, fields, ..
            } => {
                if self.records.contains_key(name) {
                    self.records.insert(name.clone(), None);
                } else {
                    self.records.insert(
                        name.clone(),
                        Some(RecordDef {
                            parent: parent.clone(),
                            fields: fields.clone(),
                        }),
                    );
                }
            }
            Stmt::Import { .. } => {}
            Stmt::Expr(e) => self.expr(e),
        }
    }

    fn expr(&mut self, e: &Expr) {
        walk_children(e, &mut |c| match c {
            Child::S(s) => self.stmt(s),
            Child::E(x) => self.expr(x),
        });
    }
}

/// 名前の衝突したレコードのフィールド名を集める
struct FieldNames<'c>(&'c mut HashSet<String>);

impl FieldNames<'_> {
    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Unchecked { stmt, .. } | Stmt::Export { stmt, .. } => self.stmt(stmt),
            Stmt::Record { fields, .. } => {
                // 衝突したかどうかに関わらず集めると広すぎるが、安全側（Unknown が増えるだけ）
                for f in fields {
                    self.0.insert(f.name.clone());
                }
            }
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => self.expr(value),
            Stmt::SetMember { recv, value, .. } => {
                self.expr(recv);
                self.expr(value);
            }
            Stmt::Function { body, .. } | Stmt::Method { body, .. } => self.expr(body),
            Stmt::Expr(e) => self.expr(e),
            Stmt::Generic { .. } | Stmt::Import { .. } => {}
        }
    }
    fn expr(&mut self, e: &Expr) {
        walk_children(e, &mut |c| match c {
            Child::S(s) => self.stmt(s),
            Child::E(x) => self.expr(x),
        });
    }
}

enum Child<'a> {
    S(&'a Stmt),
    E(&'a Expr),
}

/// 式の子（文と式）を順に渡す
fn walk_children<'a>(e: &'a Expr, f: &mut dyn FnMut(Child<'a>)) {
    use Child::E;
    match &e.kind {
        ExprKind::Void
        | ExprKind::Bool(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Ident(_) => {}
        ExprKind::List(xs) => xs.iter().for_each(|x| f(E(x))),
        ExprKind::RecordLit { fields, .. } => fields.iter().for_each(|(_, v)| f(E(v))),
        ExprKind::With { target, fields } => {
            f(E(target));
            fields.iter().for_each(|(_, v)| f(E(v)));
        }
        ExprKind::Unary { expr, .. } => f(E(expr)),
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::And(lhs, rhs) | ExprKind::Or(lhs, rhs) => {
            f(E(lhs));
            f(E(rhs));
        }
        ExprKind::Call { callee, args } => {
            f(E(callee));
            args.iter().for_each(|a| f(E(a)));
        }
        ExprKind::Member { recv, args, .. } => {
            f(E(recv));
            args.iter().for_each(|a| f(E(a)));
        }
        ExprKind::Index { target, index } => {
            f(E(target));
            f(E(index));
        }
        ExprKind::Is { expr, .. } => f(E(expr)),
        ExprKind::If { cond, then, els } => {
            f(E(cond));
            f(E(then));
            if let Some(x) = els {
                f(E(x));
            }
        }
        ExprKind::Block(stmts, tail) => {
            stmts.iter().for_each(|s| f(Child::S(s)));
            if let Some(t) = tail {
                f(E(t));
            }
        }
        ExprKind::Lambda { body, .. } => f(E(body)),
        ExprKind::For { iter, body, .. } => {
            f(E(iter));
            f(E(body));
        }
        ExprKind::While { cond, body } => {
            f(E(cond));
            f(E(body));
        }
        ExprKind::Return(value) => {
            if let Some(v) = value {
                f(E(v));
            }
        }
    }
}

/// 式の中（入れ子の関数も含む）で代入される名前
fn assigned_names(e: &Expr, out: &mut HashSet<String>) {
    fn stmt(s: &Stmt, out: &mut HashSet<String>) {
        match s {
            Stmt::Unchecked { stmt: x, .. } | Stmt::Export { stmt: x, .. } => stmt(x, out),
            Stmt::Assign { name, value, .. } => {
                out.insert(name.clone());
                assigned_names(value, out);
            }
            Stmt::Let { value, .. } => assigned_names(value, out),
            Stmt::SetMember { recv, value, .. } => {
                assigned_names(recv, out);
                assigned_names(value, out);
            }
            Stmt::Function { body, .. } | Stmt::Method { body, .. } => assigned_names(body, out),
            Stmt::Expr(x) => assigned_names(x, out),
            Stmt::Generic { .. } | Stmt::Import { .. } | Stmt::Record { .. } => {}
        }
    }
    walk_children(e, &mut |c| match c {
        Child::S(s) => stmt(s, out),
        Child::E(x) => assigned_names(x, out),
    });
}

/// 関数（function / method / ラムダ）の中から、その関数の外の `let!` に代入している名前を集める。
/// 名前だけで見るので、同じ名前の別の変数も巻き込む（絞り込まない側に倒れる）
struct ClosureAssigned<'c> {
    out: &'c mut HashSet<String>,
    /// 関数ごとの、ブロックごとの、そこで `let!` した名前（一番外側は関数ではないので積まない）。
    /// ブロックを出たら、そのブロックの `let!` はもう見えない
    locals: Vec<Vec<HashSet<String>>>,
}

impl ClosureAssigned<'_> {
    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Unchecked { stmt, .. } | Stmt::Export { stmt, .. } => self.stmt(stmt),
            Stmt::Let {
                name, mutable, value, ..
            } => {
                self.expr(value);
                if *mutable && let Some(scope) = self.locals.last_mut().and_then(|f| f.last_mut()) {
                    scope.insert(name.clone());
                }
            }
            Stmt::Assign { name, value, .. } => {
                self.expr(value);
                // 書いた所までに、この関数の中の今見えるブロックで let! していなければ、外の変数への代入
                if let Some(f) = self.locals.last()
                    && !f.iter().any(|scope| scope.contains(name))
                {
                    self.out.insert(name.clone());
                }
            }
            Stmt::SetMember { recv, value, .. } => {
                self.expr(recv);
                self.expr(value);
            }
            Stmt::Function { body, .. } | Stmt::Method { body, .. } => self.function(body),
            Stmt::Expr(e) => self.expr(e),
            Stmt::Generic { .. } | Stmt::Import { .. } | Stmt::Record { .. } => {}
        }
    }
    fn function(&mut self, body: &Expr) {
        self.locals.push(vec![HashSet::new()]);
        self.expr(body);
        self.locals.pop();
    }
    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Lambda { body, .. } => self.function(body),
            ExprKind::Block(..) => {
                if let Some(f) = self.locals.last_mut() {
                    f.push(HashSet::new());
                }
                walk_children(e, &mut |c| match c {
                    Child::S(s) => self.stmt(s),
                    Child::E(x) => self.expr(x),
                });
                if let Some(f) = self.locals.last_mut() {
                    f.pop();
                }
            }
            _ => walk_children(e, &mut |c| match c {
                Child::S(s) => self.stmt(s),
                Child::E(x) => self.expr(x),
            }),
        }
    }
}

/// 事実のうち、式 e の中で代入される名前についてのものを外す
fn without_assigned_in(facts: Facts, e: &Expr) -> Facts {
    let mut names = HashSet::new();
    assigned_names(e, &mut names);
    facts.into_iter().filter(|(n, _)| !names.contains(n)).collect()
}
