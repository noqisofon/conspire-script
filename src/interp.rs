//! 木を辿るインタプリタ。
//!
//! 末尾呼び出しは `Flow::Tail` を返してトランポリンで回すので、
//! 再帰でループを書いてもスタックが伸びない。

use crate::ast::*;
use crate::diag::{Code, Diagnostic};
use crate::value::*;
use num_bigint::BigInt;
use num_integer::Integer as _;
use num_rational::BigRational;
use num_traits::{Signed, ToPrimitive, Zero};
use std::cmp::Ordering;
use std::rc::Rc;

pub type R<T> = Result<T, Diagnostic>;

pub enum Flow {
    Value(Value),
    Tail(Value, Vec<Value>, u32),
}

impl Types {
    /// 予約された型の名前（パーサが別名を正式名に直した後の String / Integer / Boolean / Float）
    pub fn reserved(&self, name: &str) -> Option<Rc<TypeInfo>> {
        match name {
            "String" => Some(self.string.clone()),
            "Integer" => Some(self.integer.clone()),
            "Boolean" => Some(self.boolean.clone()),
            "Float" => Some(self.float.clone()),
            _ => None,
        }
    }
}

pub struct Types {
    pub any: Rc<TypeInfo>,
    pub number: Rc<TypeInfo>,
    pub rational: Rc<TypeInfo>,
    pub integer: Rc<TypeInfo>,
    pub float: Rc<TypeInfo>,
    pub string: Rc<TypeInfo>,
    pub boolean: Rc<TypeInfo>,
    pub void: Rc<TypeInfo>,
    pub list: Rc<TypeInfo>,
    pub function: Rc<TypeInfo>,
    pub generic: Rc<TypeInfo>,
    pub type_: Rc<TypeInfo>,
    pub record: Rc<TypeInfo>,
    pub console: Rc<TypeInfo>,
}

pub struct Interp {
    pub types: Types,
    /// conspire.base（どのファイルにも暗黙に import される）
    pub prelude: Env,
    /// 今実行しているモジュールの一番外側の環境（実行するファイルなら、その環境）
    pub globals: Env,
    /// 今実行しているモジュールの名前（ファイルのパス）
    pub module: Rc<str>,
    /// 実行するファイル（REPL なら "repl"）の名前。conspire.base のメソッドを置き換えてよいのはここだけ
    pub main_module: Rc<str>,
    /// 実行するファイル（と REPL）が明示的に import した名前の環境。`globals` の親で、prelude の子
    pub imports: Env,
    /// 読み込んだモジュール（正規化したパス → モジュール）
    pub modules: std::collections::HashMap<String, crate::module::Module>,
    /// 読み込み中のモジュール（正規化したパス, 表示用の名前）。循環 import を見つける
    pub loading: Vec<(String, String)>,
    /// 実行するファイル（と REPL）の import の出どころ
    pub main_origins: crate::module::Origins,
    /// テスト用：Some なら console.log の出力をここに溜める
    pub captured: Option<String>,
    /// 定義済みのマクロ（REPL では入力をまたいで使える）
    pub macros: Rc<crate::macros::MacroTable>,
    /// 実行前に静的検査をするか（`--unchecked` で false）
    pub static_check: bool,
    /// `return` で抜ける途中の値。`return` は `Code::ReturnOutside` のエラーとして一番内側の呼び出しまで巻き戻り、
    /// そこでこの値に置き換わる（関数の外まで抜けたら、そのまま「関数の外では使えません」になる）
    returning: Option<Flow>,
}

/// インタプリタを捨てたら、グローバルと prelude の表を空にしてから回収する。
/// 表を空にすれば環境 ⇄ 関数の循環が切れるので、ほとんどは参照カウントで即座に解放され、
/// 残った循環（リストやレコードの中のクロージャなど）も `collect` で片付く。
/// 呼び出し側が `live::collect()` を呼ぶ必要はない
impl Drop for Interp {
    fn drop(&mut self) {
        self.returning = None;
        let mut envs = vec![self.globals.clone(), self.imports.clone(), self.prelude.clone()];
        for m in std::mem::take(&mut self.modules).into_values() {
            envs.push(m.env);
            envs.push(m.imports);
        }
        for env in &envs {
            // 借用を外してから捨てる（捨てる途中で自動回収が走ってもよいように）
            let vars = std::mem::take(&mut *env.vars.borrow_mut());
            let funcs = std::mem::take(&mut *env.funcs.borrow_mut());
            drop(vars);
            drop(funcs);
        }
        dumpster::unsync::collect();
    }
}

fn builtin_type(name: &str, parent: Option<&Rc<TypeInfo>>) -> Rc<TypeInfo> {
    Rc::new(TypeInfo {
        name: name.to_string(),
        parent: parent.cloned(),
        fields: None,
        field_types: vec![],
        optional: vec![],
        module: crate::module::BASE.into(),
        line: 0,
    })
}

struct Plan {
    arounds: Vec<Method>,
    befores: Vec<Method>,
    primaries: Vec<Method>,
    afters: Vec<Method>,
}

impl Interp {
    pub fn new(module: &str) -> Interp {
        let any = builtin_type("Any", None);
        let number = builtin_type("Number", Some(&any));
        let rational = builtin_type("Rational", Some(&number));
        let integer = builtin_type("Integer", Some(&rational));
        let float = builtin_type("Float", Some(&number));
        let function = builtin_type("Function", Some(&any));
        let types = Types {
            string: builtin_type("String", Some(&any)),
            boolean: builtin_type("Boolean", Some(&any)),
            void: builtin_type("Void", Some(&any)),
            list: builtin_type("List", Some(&any)),
            generic: builtin_type("Generic", Some(&function)),
            type_: builtin_type("Type", Some(&any)),
            record: builtin_type("Record", Some(&any)),
            console: builtin_type("Console", Some(&any)),
            any,
            number,
            rational,
            integer,
            float,
            function,
        };
        crate::value::live::install_collect_condition();
        let prelude = Scope::new(None);
        let imports = Scope::new(Some(prelude.clone()));
        let globals = Scope::new(Some(imports.clone()));
        let mut it = Interp {
            types,
            prelude,
            globals,
            imports,
            modules: Default::default(),
            loading: vec![],
            main_origins: Default::default(),
            module: module.into(),
            main_module: module.into(),
            captured: None,
            macros: crate::macros::MacroTable::new(),
            static_check: true,
            returning: None,
        };
        crate::builtins::install(&mut it);
        it
    }

    // ------------------------------------------------------------- running

    pub fn run(&mut self, stmts: &[Stmt]) -> R<()> {
        let env = self.globals.clone();
        for s in stmts {
            if let Err(d) = self.exec(s, &env) {
                self.returning = None;
                return Err(d);
            }
        }
        Ok(())
    }

    /// REPL 用：文を実行して最後の式の値を返す
    pub fn run_repl(&mut self, stmts: &[Stmt], tail: Option<&Expr>) -> R<Value> {
        let env = self.globals.clone();
        let r = (|| {
            for s in stmts {
                self.exec(s, &env)?;
            }
            match tail {
                Some(e) => self.eval(e, &env),
                None => Ok(Value::Void),
            }
        })();
        if r.is_err() {
            self.returning = None;
        }
        r
    }

    pub fn print(&mut self, s: &str) {
        match &mut self.captured {
            Some(buf) => {
                buf.push_str(s);
                buf.push('\n');
            }
            None => println!("{}", s),
        }
    }

    // ---------------------------------------------------------------- types

    pub fn type_of(&self, v: &Value) -> Rc<TypeInfo> {
        let t = &self.types;
        match v {
            Value::Void => t.void.clone(),
            Value::Bool(_) => t.boolean.clone(),
            Value::Int(_) => t.integer.clone(),
            Value::Rat(_) => t.rational.clone(),
            Value::Float(_) => t.float.clone(),
            Value::Str(_) => t.string.clone(),
            Value::List(_) => t.list.clone(),
            Value::Record(r) => r.ty.clone(),
            Value::Type(_) => t.type_.clone(),
            Value::Closure(_) | Value::Native(..) | Value::Next(_) => t.function.clone(),
            Value::Generic(_) => t.generic.clone(),
            Value::Console => t.console.clone(),
        }
    }

    fn resolve_type(&self, name: &str, env: &Env, line: u32) -> R<Rc<TypeInfo>> {
        // 予約された型の名前は、同名の変数があっても組み込みの型として読む
        if let Some(t) = self.types.reserved(name) {
            return Ok(t);
        }
        match env.lookup(name) {
            Some(Value::Type(t)) => Ok(t),
            Some(_) => Err(Diagnostic::runtime(format!("`{}` は型ではありません", name), line)),
            None => {
                let mut msg = format!("`{}` という型はありません", name);
                if let Some(c) = self.case_insensitive_type(name, env) {
                    msg.push_str(&format!("。`{}` を意図していましたか？", c));
                }
                Err(Diagnostic::runtime(msg, line))
            }
        }
    }

    /// 大文字・小文字だけ違う型の名前（`number` → `Number`、`piyo` → `Piyo`）を探す
    fn case_insensitive_type(&self, name: &str, env: &Env) -> Option<String> {
        let mut cs = name.chars();
        let first = cs.next()?;
        let rest: String = cs.collect();
        let cands = [
            first.to_uppercase().collect::<String>() + &rest,
            first.to_lowercase().collect::<String>() + &rest,
        ];
        cands.into_iter().filter(|c| c != name).find_map(|c| {
            if self.types.reserved(&c).is_some() {
                return Some(c);
            }
            match env.lookup(&c) {
                Some(Value::Type(t)) => Some(t.name.clone()),
                _ => None,
            }
        })
    }

    fn inst_spec(&self, t: Rc<TypeInfo>) -> Spec {
        if Rc::ptr_eq(&t, &self.types.any) {
            Spec::Any
        } else if Rc::ptr_eq(&t, &self.types.void) {
            Spec::Void
        } else {
            Spec::Instance(t)
        }
    }

    fn spec_of(&self, ty: &TypeExpr, env: &Env, line: u32) -> R<Spec> {
        Ok(match ty {
            TypeExpr::Any => Spec::Any,
            TypeExpr::Void => Spec::Void,
            TypeExpr::Named(n) => self.inst_spec(self.resolve_type(n, env, line)?),
            TypeExpr::Apply(n, args) if n == "Type" => match args.as_slice() {
                [TypeExpr::Named(inner)] => Spec::TypeOf(self.resolve_type(inner, env, line)?),
                _ => {
                    return Err(Diagnostic::runtime(
                        "`Type[...]` には型の名前を一つ書いてください",
                        line,
                    ));
                }
            },
            TypeExpr::Apply(n, _) => self.inst_spec(self.resolve_type(n, env, line)?),
            TypeExpr::Union(_) => {
                return Err(Diagnostic::runtime(
                    "メソッドの引数（ディスパッチ条件）には `|` を使えません。メソッドを分けてください",
                    line,
                ));
            }
        })
    }

    pub fn spec_matches(&self, s: &Spec, v: &Value) -> bool {
        match s {
            Spec::Any => true,
            Spec::Void => matches!(v, Value::Void),
            Spec::Instance(t) => self.type_of(v).is_subtype_of(t),
            Spec::TypeOf(t) => matches!(v, Value::Type(u) if u.is_subtype_of(t)),
        }
    }

    pub fn value_matches(&self, v: &Value, ty: &TypeExpr, env: &Env, line: u32) -> R<bool> {
        Ok(match ty {
            TypeExpr::Union(alts) => {
                for a in alts {
                    if self.value_matches(v, a, env, line)? {
                        return Ok(true);
                    }
                }
                false
            }
            other => {
                let s = self.spec_of(other, env, line)?;
                self.spec_matches(&s, v)
            }
        })
    }

    // ------------------------------------------------------------ dispatch

    fn spec_rank(s: &Spec) -> usize {
        match s {
            Spec::Any => 0,
            Spec::Instance(t) => 10 * (t.depth() + 1),
            Spec::Void => 100,
            Spec::TypeOf(t) => 1000 + 10 * (t.depth() + 1),
        }
    }

    fn spec_le(&self, a: &Spec, b: &Spec) -> bool {
        match (a, b) {
            (_, Spec::Any) => true,
            (Spec::Any, _) => false,
            (Spec::Void, Spec::Void) => true,
            (Spec::Void, Spec::Instance(t)) => self.types.void.is_subtype_of(t),
            (Spec::Instance(x), Spec::Instance(y)) => x.is_subtype_of(y),
            (Spec::TypeOf(x), Spec::TypeOf(y)) => x.is_subtype_of(y),
            (Spec::TypeOf(_), Spec::Instance(y)) => self.types.type_.is_subtype_of(y),
            _ => false,
        }
    }

    fn method_le(&self, a: &Method, b: &Method, n: usize) -> bool {
        (0..n).all(|i| {
            let sa = a.specs.get(i).unwrap_or(&Spec::Any);
            let sb = b.specs.get(i).unwrap_or(&Spec::Any);
            self.spec_le(sa, sb)
        })
    }

    /// a が b より厳密に特殊か
    fn method_lt(&self, a: &Method, b: &Method, n: usize) -> bool {
        self.method_le(a, b, n) && (!self.method_le(b, a, n) || (!a.variadic && b.variadic))
    }

    fn method_rank(m: &Method) -> usize {
        m.specs.iter().map(Self::spec_rank).sum::<usize>() * 2 + if m.variadic { 0 } else { 1 }
    }

    fn applicable(&self, m: &Method, args: &[Value]) -> bool {
        let arity_ok = if m.variadic {
            args.len() >= m.specs.len()
        } else {
            args.len() == m.specs.len()
        };
        arity_ok && m.specs.iter().zip(args).all(|(s, v)| self.spec_matches(s, v))
    }

    fn dispatch(&self, g: &Gc<Generic>, args: &[Value], line: u32) -> R<Plan> {
        let mut plan = Plan {
            arounds: vec![],
            befores: vec![],
            primaries: vec![],
            afters: vec![],
        };
        for m in g.methods.borrow().iter() {
            if self.applicable(m, args) {
                match m.qualifier {
                    Qualifier::Primary => plan.primaries.push(m.clone()),
                    Qualifier::Before => plan.befores.push(m.clone()),
                    Qualifier::After => plan.afters.push(m.clone()),
                    Qualifier::Around => plan.arounds.push(m.clone()),
                }
            }
        }
        if plan.primaries.is_empty() {
            let tys: Vec<String> = args.iter().map(|a| self.type_of(a).name.clone()).collect();
            return Err(Diagnostic::runtime(
                format!("`{}({})` を受け取るメソッドがありません", g.name, tys.join(", ")),
                line,
            ));
        }
        let by_rank = |v: &mut Vec<Method>| v.sort_by(|a, b| Self::method_rank(b).cmp(&Self::method_rank(a)));
        by_rank(&mut plan.primaries);
        by_rank(&mut plan.arounds);
        by_rank(&mut plan.befores);
        by_rank(&mut plan.afters);
        plan.afters.reverse(); // after は一般的なものから
        // 1 位が、当てはまる他のすべてのメソッドより厳密に特殊でなければ曖昧
        let n = args.len();
        let first = &plan.primaries[0];
        if let Some(other) = plan.primaries[1..].iter().find(|m| !self.method_lt(first, m, n)) {
            let tys: Vec<String> = args.iter().map(|a| self.type_of(a).name.clone()).collect();
            return Err(Diagnostic::runtime(
                format!(
                    "`{}({})` に当てはまるメソッドが複数あって選べません（{}行目と{}行目）",
                    g.name,
                    tys.join(", "),
                    first.line,
                    other.line
                ),
                line,
            ));
        }
        Ok(plan)
    }

    fn invoke(&mut self, m: &Method, args: Vec<Value>, next: Option<Gc<NextMethod>>, line: u32) -> R<Value> {
        match &m.imp {
            Imp::Closure(c) => self.call_closure(c.clone(), args, next, line),
            Imp::Native(f) => f(self, &args, line),
            Imp::Accessor(i) => match &args[0] {
                Value::Record(r) => Ok(r.values[*i].clone()),
                _ => unreachable!(),
            },
        }
    }

    fn call_closure(&mut self, c: Gc<Closure>, args: Vec<Value>, next: Option<Gc<NextMethod>>, line: u32) -> R<Value> {
        let env = self.bind_params(&c, args, line, next)?;
        let r = self.eval_t(&c.body, &env);
        let v = match self.caught_return(r).map_err(|d| d.in_file(&c.module))? {
            Flow::Value(v) => v,
            // 本体の末尾で書いた呼び出しなので、そのエラーはこの関数のファイルのもの
            Flow::Tail(f, a, l) => self.apply(f, a, l).map_err(|d| d.in_file(&c.module))?,
        };
        self.check_ret(&RetCheck::of(&c), &v)?;
        Ok(v)
    }

    /// 戻り値の型注釈を確かめる
    fn check_ret(&self, r: &RetCheck, v: &Value) -> R<()> {
        if r.specs.is_empty() || r.specs.iter().any(|s| self.spec_matches(s, v)) {
            return Ok(());
        }
        let want: Vec<String> = r.specs.iter().map(spec_name).collect();
        Err(Diagnostic::runtime(
            format!(
                "`{}` は {} を返すはずですが、{} を返しました",
                r.name,
                want.join(" | "),
                self.type_of(v).name
            ),
            r.line,
        )
        .in_file(&r.module))
    }

    /// 関数の本体を評価した結果のうち、`return` で抜けてきたものを普通の値（か末尾呼び出し）に戻す
    fn caught_return(&mut self, r: R<Flow>) -> R<Flow> {
        match r {
            Err(d) if d.code == Code::ReturnOutside => match self.returning.take() {
                Some(f) => Ok(f),
                None => Err(d),
            },
            other => other,
        }
    }

    fn check_method_args(&self, g: &Generic, m: &Method, args: &[Value], line: u32) -> R<()> {
        if self.applicable(m, args) {
            return Ok(());
        }
        let tys: Vec<String> = args.iter().map(|a| self.type_of(a).name.clone()).collect();
        let mut expected: Vec<String> = m.specs.iter().map(spec_name).collect();
        if m.variadic {
            expected.push("...".into());
        }
        Err(Diagnostic::runtime(
            format!(
                "callNextMethod の引数 `{}({})` が次のメソッド `{}({})` と合いません",
                g.name,
                tys.join(", "),
                g.name,
                expected.join(", "),
            ),
            line,
        ))
    }

    /// before / after / around 付きの呼び出し（CLOS の標準メソッド結合）
    fn run_next(&mut self, ctx: &NextMethod, args: Vec<Value>, line: u32) -> R<Value> {
        if let Some((first, rest)) = ctx.arounds.split_first() {
            self.check_method_args(&ctx.generic, first, &args, line)?;
            let next = Gc::new(NextMethod {
                generic: ctx.generic.clone(),
                args: args.clone(),
                arounds: rest.to_vec(),
                befores: ctx.befores.clone(),
                primaries: ctx.primaries.clone(),
                afters: ctx.afters.clone(),
            });
            return self.invoke(first, args, Some(next), line);
        }
        let (first, rest) = match ctx.primaries.split_first() {
            Some(x) => x,
            None => {
                return Err(Diagnostic::runtime(
                    format!("`{}` に次のメソッドがありません（callNextMethod）", ctx.generic.name),
                    line,
                ));
            }
        };
        // `:before` の副作用が走る前に、これから呼ぶメソッドすべてに引数が合うか確かめる
        for b in &ctx.befores {
            self.check_method_args(&ctx.generic, b, &args, line)?;
        }
        self.check_method_args(&ctx.generic, first, &args, line)?;
        for a in &ctx.afters {
            self.check_method_args(&ctx.generic, a, &args, line)?;
        }
        for b in &ctx.befores {
            self.invoke(b, args.clone(), None, line)?;
        }
        let next = if rest.is_empty() {
            None
        } else {
            Some(Gc::new(NextMethod {
                generic: ctx.generic.clone(),
                args: args.clone(),
                arounds: vec![],
                befores: vec![],
                primaries: rest.to_vec(),
                afters: vec![],
            }))
        };
        let result = self.invoke(first, args.clone(), next, line)?;
        for a in &ctx.afters {
            self.invoke(a, args.clone(), None, line)?;
        }
        Ok(result)
    }

    fn bind_params(&mut self, c: &Closure, args: Vec<Value>, line: u32, next: Option<Gc<NextMethod>>) -> R<Env> {
        if args.len() != c.params.len() {
            return Err(Diagnostic::runtime(
                format!(
                    "`{}` は引数を{}個取りますが、{}個渡されました",
                    c.name,
                    c.params.len(),
                    args.len()
                ),
                line,
            ));
        }
        for (i, s) in c.checks.iter().enumerate() {
            if !self.spec_matches(s, &args[i]) {
                return Err(Diagnostic::runtime(
                    format!(
                        "`{}` の引数 `{}` は {} のはずですが、{} が渡されました",
                        c.name,
                        c.params[i].name,
                        spec_name(s),
                        self.type_of(&args[i]).name
                    ),
                    line,
                ));
            }
        }
        let env = Scope::new(Some(c.env.clone()));
        for (p, v) in c.params.iter().zip(args) {
            env.define(&p.name, v, false);
        }
        if let Some(n) = next {
            env.define("callNextMethod", Value::Next(n), false);
        }
        Ok(env)
    }

    /// 呼び出し。末尾呼び出しはここで回る。
    pub fn apply(&mut self, f: Value, args: Vec<Value>, line: u32) -> R<Value> {
        // 末尾呼び出しで回る間に通った関数の戻り値の型注釈。最後の値はどれの戻り値でもあるので、全部で確かめる。
        // 同じ注釈は一つにまとめるので、末尾再帰でも溜まらない（定数の空間のまま）
        let mut pending: Vec<RetCheck> = vec![];
        let v = self.apply_loop(f, args, line, &mut pending)?;
        for r in &pending {
            self.check_ret(r, &v)?;
        }
        Ok(v)
    }

    fn apply_loop(
        &mut self,
        mut f: Value,
        mut args: Vec<Value>,
        mut line: u32,
        pending: &mut Vec<RetCheck>,
    ) -> R<Value> {
        let mut next: Option<Gc<NextMethod>> = None;
        // 末尾呼び出しで回っているときの、呼び出しを書いた関数のファイル。
        // 引数の検査・ディスパッチ・組み込み関数のエラーは、呼び出しを書いた所のもの
        let mut tail_from: Option<Rc<str>> = None;
        macro_rules! at_caller {
            ($e:expr) => {
                $e.map_err(|d| match &tail_from {
                    Some(m) => d.in_file(m),
                    None => d,
                })
            };
        }
        loop {
            match f {
                Value::Closure(c) => {
                    let env = at_caller!(self.bind_params(&c, args, line, next.take()))?;
                    if !c.ret.is_empty()
                        && !pending.iter().any(|r| {
                            r.specs.len() == c.ret.len() && r.specs.iter().zip(&c.ret).all(|(a, b)| same_spec(a, b))
                        })
                    {
                        pending.push(RetCheck::of(&c));
                    }
                    // 本体の中のエラーは、関数を定義したファイルのもの
                    let r = self.eval_t(&c.body, &env);
                    match self.caught_return(r).map_err(|d| d.in_file(&c.module))? {
                        Flow::Value(v) => return Ok(v),
                        Flow::Tail(nf, na, nl) => {
                            tail_from = Some(c.module.clone());
                            f = nf;
                            args = na;
                            line = nl;
                        }
                    }
                }
                Value::Generic(g) => {
                    let plan = at_caller!(self.dispatch(&g, &args, line))?;
                    if plan.arounds.is_empty() && plan.befores.is_empty() && plan.afters.is_empty() {
                        let first = plan.primaries[0].clone();
                        match first.imp {
                            Imp::Closure(c) => {
                                if plan.primaries.len() > 1 {
                                    next = Some(Gc::new(NextMethod {
                                        generic: g.clone(),
                                        args: args.clone(),
                                        arounds: vec![],
                                        befores: vec![],
                                        primaries: plan.primaries[1..].to_vec(),
                                        afters: vec![],
                                    }));
                                }
                                f = Value::Closure(c);
                            }
                            _ => return at_caller!(self.invoke(&first, args, None, line)),
                        }
                    } else {
                        let ctx = NextMethod {
                            generic: g.clone(),
                            args: args.clone(),
                            arounds: plan.arounds,
                            befores: plan.befores,
                            primaries: plan.primaries,
                            afters: plan.afters,
                        };
                        return at_caller!(self.run_next(&ctx, args, line));
                    }
                }
                Value::Native(_, n) => return at_caller!(n(self, &args, line)),
                Value::Next(ctx) => {
                    let args = if args.is_empty() { ctx.args.clone() } else { args };
                    return at_caller!(self.run_next(&ctx, args, line));
                }
                Value::Type(t) => {
                    return at_caller!(Err(Diagnostic::runtime(
                        format!(
                            "型は呼び出せません。`{}.new(...)` か `{} {{ ... }}` を使ってください",
                            t.name, t.name
                        ),
                        line,
                    )));
                }
                other => {
                    return at_caller!(Err(Diagnostic::runtime(
                        format!("{} は呼び出せません", self.type_of(&other).name),
                        line,
                    )));
                }
            }
        }
    }

    // ------------------------------------------------------------- statements

    /// method / generic / record のアクセサを定義するとき、足す先の総称関数を探す。
    /// 関数の名前空間だけを見るので、同じ名前の変数とはぶつからない。
    /// 一番近い総称関数を再利用し、function ならエラーにする（黙って置き換えない）。
    fn lookup_generic_for_def(&self, name: &str, env: &Env, line: u32, pure: bool) -> R<Gc<Generic>> {
        match env.lookup_func(name) {
            Some(Value::Generic(g)) => Ok(g),
            Some(Value::Closure(_)) => Err(Diagnostic::runtime(
                format!(
                    "`{}` は function なので、総称関数にはできません。最初から generic で宣言してください",
                    name
                ),
                line,
            )),
            Some(other) => Err(Diagnostic::runtime(
                format!("`{}` は総称関数ではありません（{}）", name, self.type_of(&other).name),
                line,
            )),
            None => {
                let g = Generic::new(name, pure, line, self.module.clone());
                env.define_func(name, Value::Generic(g.clone()));
                Ok(g)
            }
        }
    }

    /// レコードのフィールドの型（静的検査用）。分からなければ空。
    /// 自分自身を指す型は、まだ定義していない（または REPL の古い定義を指してしまう）ので分からない扱いにする
    fn field_specs(&self, ty: &TypeExpr, own: &str, env: &Env) -> Vec<Spec> {
        fn mentions(t: &TypeExpr, own: &str) -> bool {
            match t {
                TypeExpr::Named(n) => n == own,
                TypeExpr::Apply(n, args) => n == own || args.iter().any(|a| mentions(a, own)),
                TypeExpr::Union(alts) => alts.iter().any(|a| mentions(a, own)),
                TypeExpr::Any | TypeExpr::Void => false,
            }
        }
        if mentions(ty, own) {
            return vec![];
        }
        let alts: Vec<&TypeExpr> = match ty {
            TypeExpr::Union(alts) => alts.iter().collect(),
            other => vec![other],
        };
        let mut out = vec![];
        for a in alts {
            match self.spec_of(a, env, 0) {
                Ok(s) => out.push(s),
                Err(_) => return vec![],
            }
        }
        out
    }

    fn make_closure(&self, name: &str, sig: Sig, body: &Rc<Expr>, env: &Env, line: u32, check: bool) -> R<Gc<Closure>> {
        let Sig { params, ret } = sig;
        let ret = match ret {
            None | Some(TypeExpr::Any) => vec![],
            Some(TypeExpr::Union(alts)) => alts.iter().map(|a| self.spec_of(a, env, line)).collect::<R<Vec<_>>>()?,
            Some(t) => vec![self.spec_of(t, env, line)?],
        };
        let ret = if ret.iter().any(|s| matches!(s, Spec::Any)) {
            vec![]
        } else {
            ret
        };
        let checks = if check && params.iter().any(|p| !matches!(p.ty, TypeExpr::Any)) {
            params
                .iter()
                .map(|p| self.spec_of(&p.ty, env, line))
                .collect::<R<Vec<_>>>()?
        } else {
            vec![]
        };
        crate::value::live::inc(&crate::value::live::CLOSURES);
        Ok(Gc::new(Closure {
            name: name.to_string(),
            params: params.to_vec(),
            body: body.clone(),
            env: env.clone(),
            line,
            checks,
            ret,
            module: self.module.clone(),
        }))
    }

    pub fn exec(&mut self, s: &Stmt, env: &Env) -> R<()> {
        match s {
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                line,
                ..
            } => {
                let v = self.eval(value, env)?;
                if let Some(ty) = ty
                    && !self.value_matches(&v, ty, env, *line)?
                {
                    return Err(Diagnostic::runtime(
                        format!(
                            "`{}` は {} のはずですが、{} でした",
                            name,
                            type_expr_name(ty),
                            self.type_of(&v).name
                        ),
                        *line,
                    ));
                }
                match ty {
                    Some(t) if *mutable => env.define_typed(name, v, Rc::new(t.clone())),
                    _ => env.define(name, v, *mutable),
                }
            }
            Stmt::Assign { name, value, line, col } => {
                let v = self.eval(value, env)?;
                if let Some(ty) = env.var_type(name)
                    && !self.value_matches(&v, &ty, env, *line)?
                {
                    return Err(Diagnostic::runtime(
                        format!(
                            "`{}` は {} のはずですが、{} を代入しようとしました",
                            name,
                            type_expr_name(&ty),
                            self.type_of(&v).name
                        ),
                        *line,
                    ));
                }
                match env.assign(name, v) {
                    AssignResult::Ok => {}
                    AssignResult::Immutable => {
                        return Err(Diagnostic::new(Code::LetReassign, *line, *col, name.chars().count()).arg(name));
                    }
                    AssignResult::NotFound if env.lookup_func(name).is_some() => {
                        return Err(Diagnostic::runtime(
                            format!("`{}` は関数なので代入できません", name),
                            *line,
                        ));
                    }
                    AssignResult::NotFound => {
                        return Err(Diagnostic::runtime(format!("`{}` は定義されていません", name), *line));
                    }
                }
            }
            Stmt::SetMember {
                recv,
                name,
                value,
                line,
                col,
            } => {
                let r = self.eval(recv, env)?;
                if let Value::Record(_) = r {
                    let what = match &recv.kind {
                        ExprKind::Ident(n) => n.clone(),
                        _ => "x".into(),
                    };
                    return Err(Diagnostic::new(Code::ImmutableRecord, *line, *col, what.chars().count()).arg(&what));
                }
                let v = self.eval(value, env)?;
                let mut cs = name.chars();
                let first = cs.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                let setter = format!("set{}{}!", first, cs.as_str());
                let f = env.lookup_func(&setter).ok_or_else(|| {
                    Diagnostic::runtime(format!("`{}` がないので `.{} =` で代入できません", setter, name), *line)
                })?;
                self.apply(f, vec![r, v], *line)?;
            }
            Stmt::Function {
                name,
                params,
                ret,
                body,
                line,
            } => {
                let c = self.make_closure(
                    name,
                    Sig {
                        params,
                        ret: ret.as_ref(),
                    },
                    body,
                    env,
                    *line,
                    true,
                )?;
                if matches!(env.funcs.borrow().get(name), Some(Value::Generic(_))) {
                    return Err(Diagnostic::runtime(
                        format!(
                            "`{}` は総称関数なので、function で置き換えられません。method を足してください",
                            name
                        ),
                        *line,
                    ));
                }
                env.define_func(name, Value::Closure(c));
            }
            Stmt::Generic {
                name,
                params: _,
                pure,
                line,
            } => {
                // method と同じく、見えている総称関数（組み込みを含む）があればそれを使う
                self.lookup_generic_for_def(name, env, *line, *pure)?;
            }
            Stmt::Method {
                name,
                qualifier,
                params,
                ret,
                body,
                line,
                ..
            } => {
                let g = self.lookup_generic_for_def(name, env, *line, false)?;
                let specs = params
                    .iter()
                    .map(|p| self.spec_of(&p.ty, env, *line))
                    .collect::<R<Vec<_>>>()?;
                let c = self.make_closure(
                    name,
                    Sig {
                        params,
                        ret: ret.as_ref(),
                    },
                    body,
                    env,
                    *line,
                    false,
                )?;
                // 戻り値の型注釈は、import した側の静的検査にも見せる
                let ret_specs = if c.ret.is_empty() { None } else { Some(c.ret.clone()) };
                let mut ms = g.methods.borrow_mut();
                let same = |m: &Method| {
                    std::mem::discriminant(&m.qualifier) == std::mem::discriminant(qualifier)
                        && m.specs.len() == specs.len()
                        && !m.variadic
                        && m.specs.iter().zip(&specs).all(|(a, b)| same_spec(a, b))
                };
                // 別のモジュールが定義した同じ条件のメソッドは置き換えない（黙って横取りしない）。
                // conspire.base の組み込みのメソッドを置き換えられるのは、実行するファイル（と REPL）だけ。
                // import されるモジュールが置き換えると、import した側の知らないうちに組み込みの意味が変わるため
                if let Some(m) = ms.iter().find(|m| {
                    same(m)
                        && *m.module != *self.module
                        && (&*m.module != crate::module::BASE || *self.module != *self.main_module)
                }) {
                    let specs: Vec<String> = specs.iter().map(spec_name).collect();
                    let what = if &*m.module == crate::module::BASE {
                        format!("{} の組み込み。置き換えられるのは実行するファイルだけです", m.module)
                    } else {
                        m.module.to_string()
                    };
                    return Err(Diagnostic::runtime(
                        format!(
                            "`{}({})` のメソッドは別のモジュール（{}）で定義されています",
                            name,
                            specs.join(", "),
                            what
                        ),
                        *line,
                    ));
                }
                // `:around` / `:before` / `:after` は組み込みのメソッドより先に（または前後に）走るので、
                // 置き換えと同じく組み込みの挙動を変えられる。実行するファイル（と REPL）以外では、
                // 当てはまる引数が組み込みのメソッドと重なる修飾子つきのメソッドを足せない
                if !matches!(qualifier, Qualifier::Primary) && *self.module != *self.main_module {
                    let overlaps = |m: &Method| {
                        let arity = if m.variadic {
                            specs.len() >= m.specs.len()
                        } else {
                            specs.len() == m.specs.len()
                        };
                        arity
                            && m.specs
                                .iter()
                                .zip(&specs)
                                .all(|(a, b)| self.spec_le(a, b) || self.spec_le(b, a))
                    };
                    if let Some(m) = ms.iter().find(|m| &*m.module == crate::module::BASE && overlaps(m)) {
                        let mut base: Vec<String> = m.specs.iter().map(spec_name).collect();
                        if m.variadic {
                            base.push("...".into());
                        }
                        let q = match qualifier {
                            Qualifier::Before => ":before",
                            Qualifier::After => ":after",
                            _ => ":around",
                        };
                        return Err(Diagnostic::runtime(
                            format!(
                                "{} の組み込みの `{}({})` に `{}` を重ねられるのは、実行するファイルだけです",
                                crate::module::BASE,
                                name,
                                base.join(", "),
                                q
                            ),
                            *line,
                        ));
                    }
                }
                // 同じ条件・同じ修飾子のメソッドは置き換える（REPL で定義し直せるように）
                ms.retain(|m| !same(m));
                ms.push(Method {
                    specs,
                    variadic: false,
                    qualifier: qualifier.clone(),
                    imp: Imp::Closure(c),
                    line: *line,
                    ret: ret_specs,
                    module: self.module.clone(),
                });
            }
            Stmt::Record {
                name,
                parent,
                fields,
                line,
            } => {
                let (parent_ty, mut all_fields, mut field_types, mut optional) = match parent {
                    Some(p) => {
                        let pt = self.resolve_type(p, env, *line)?;
                        let pf = pt.fields.clone().ok_or_else(|| {
                            Diagnostic::runtime(format!("`{}` はレコードではないので親にできません", p), *line)
                        })?;
                        let mut pft = pt.field_types.clone();
                        pft.resize(pf.len(), vec![]);
                        let mut po = pt.optional.clone();
                        po.resize(pf.len(), false);
                        (pt, pf, pft, po)
                    }
                    None => (self.types.record.clone(), vec![], vec![], vec![]),
                };
                let inherited = all_fields.len();
                for f in fields {
                    if all_fields.contains(&f.name) {
                        return Err(Diagnostic::runtime(
                            format!("フィールド `{}` が重複しています", f.name),
                            *line,
                        ));
                    }
                    all_fields.push(f.name.clone());
                    let mut specs = self.field_specs(&f.ty, name, env);
                    // 省略できるフィールドは void も入る（分からない型なら分からないまま）
                    if f.optional && !specs.is_empty() && !specs.iter().any(|s| matches!(s, Spec::Void)) {
                        specs.push(Spec::Void);
                    }
                    field_types.push(specs);
                    optional.push(f.optional);
                }
                let ty = Rc::new(TypeInfo {
                    name: name.clone(),
                    parent: Some(parent_ty),
                    fields: Some(all_fields.clone()),
                    field_types,
                    optional,
                    module: self.module.to_string(),
                    line: *line,
                });
                env.define(name, Value::Type(ty.clone()), false);
                // フィールドと同じ名前の総称関数（アクセサ）を作る
                for (i, f) in all_fields.iter().enumerate().skip(inherited) {
                    let g = self.lookup_generic_for_def(f, env, *line, false)?;
                    g.methods.borrow_mut().push(Method {
                        specs: vec![Spec::Instance(ty.clone())],
                        variadic: false,
                        qualifier: Qualifier::Primary,
                        imp: Imp::Accessor(i),
                        line: *line,
                        ret: None,
                        module: self.module.clone(),
                    });
                }
            }
            // import は実行の前に読み込んである（module.rs）
            Stmt::Import { .. } => {}
            Stmt::Export { stmt, .. } => self.exec(stmt, env)?,
            Stmt::Expr(e) => {
                self.eval(e, env)?;
            }
            Stmt::Unchecked { stmt, .. } => self.exec(stmt, env)?,
        }
        Ok(())
    }

    // ------------------------------------------------------------ expressions

    pub fn eval(&mut self, e: &Expr, env: &Env) -> R<Value> {
        match self.eval_t(e, env)? {
            Flow::Value(v) => Ok(v),
            Flow::Tail(f, args, line) => self.apply(f, args, line),
        }
    }

    fn eval_args(&mut self, args: &[Expr], env: &Env) -> R<Vec<Value>> {
        args.iter().map(|a| self.eval(a, env)).collect()
    }

    fn eval_bool(&mut self, e: &Expr, env: &Env, what: &str) -> R<bool> {
        match self.eval(e, env)? {
            Value::Bool(b) => Ok(b),
            other => {
                let _ = what;
                Err(Diagnostic::new(Code::NonBooleanCondition, e.line, e.col, 1).arg(&self.type_of(&other).name))
            }
        }
    }

    /// 条件を評価する。`is` で束縛された名前があれば、それを入れた環境を返す。
    fn eval_cond(&mut self, e: &Expr, env: &Env) -> R<Option<Env>> {
        match &e.kind {
            ExprKind::Is { expr, pat } => {
                let v = self.eval(expr, env)?;
                let mut binds = Vec::new();
                if self.match_pattern(pat, &v, env, &mut binds, e.line)? {
                    if binds.is_empty() {
                        return Ok(Some(env.clone()));
                    }
                    let inner = Scope::new(Some(env.clone()));
                    for (n, v) in binds {
                        inner.define(&n, v, false);
                    }
                    Ok(Some(inner))
                } else {
                    Ok(None)
                }
            }
            ExprKind::And(l, r) => match self.eval_cond(l, env)? {
                Some(e1) => self.eval_cond(r, &e1),
                None => Ok(None),
            },
            _ => Ok(if self.eval_bool(e, env, "if の条件")? {
                Some(env.clone())
            } else {
                None
            }),
        }
    }

    pub fn match_pattern(
        &mut self,
        p: &Pattern,
        v: &Value,
        env: &Env,
        binds: &mut Vec<(String, Value)>,
        line: u32,
    ) -> R<bool> {
        Ok(match p {
            Pattern::Wildcard => true,
            Pattern::Void => matches!(v, Value::Void),
            Pattern::Bind(n) => {
                binds.push((n.clone(), v.clone()));
                true
            }
            Pattern::Literal(e) => {
                let lit = self.eval(e, env)?;
                crate::builtins::equal(v, &lit)
            }
            Pattern::Type { ty, bind, fields } => {
                if !self.value_matches(v, ty, env, line)? {
                    return Ok(false);
                }
                if let Some(fs) = fields {
                    let r = match v {
                        Value::Record(r) => r.clone(),
                        _ => return Ok(false),
                    };
                    let names = r.ty.fields.as_ref().unwrap();
                    for (f, sub) in fs {
                        let i = names.iter().position(|n| n == f).ok_or_else(|| {
                            Diagnostic::runtime(format!("{} にフィールド `{}` はありません", r.ty.name, f), line)
                        })?;
                        if !self.match_pattern(sub, &r.values[i], env, binds, line)? {
                            return Ok(false);
                        }
                    }
                }
                if let Some(b) = bind {
                    binds.push((b.clone(), v.clone()));
                }
                true
            }
            Pattern::List { items, rest } => {
                let xs = match v {
                    Value::List(xs) => xs.clone(),
                    _ => return Ok(false),
                };
                let ok_len = if rest.is_some() {
                    xs.len() >= items.len()
                } else {
                    xs.len() == items.len()
                };
                if !ok_len {
                    return Ok(false);
                }
                for (p, x) in items.iter().zip(xs.iter()) {
                    if !self.match_pattern(p, x, env, binds, line)? {
                        return Ok(false);
                    }
                }
                if let Some(r) = rest {
                    binds.push((r.clone(), Value::list(xs[items.len()..].to_vec())));
                }
                true
            }
        })
    }

    fn eval_block(&mut self, stmts: &[Stmt], tail: &Option<Box<Expr>>, env: &Env) -> R<Flow> {
        let inner = Scope::new(Some(env.clone()));
        for s in stmts {
            self.exec(s, &inner)?;
        }
        match tail {
            Some(e) => self.eval_t(e, &inner),
            None => Ok(Flow::Value(Value::Void)),
        }
    }

    /// `return`。値を預けて、一番内側の呼び出しまで `Code::ReturnOutside` で巻き戻す。
    /// （`eval_t` から切り出してある。`eval_t` のスタックの大きさは非末尾再帰の深さに効く）
    #[inline(never)]
    fn eval_return(&mut self, value: Option<&Expr>, e: &Expr, env: &Env) -> R<Flow> {
        // `return f(x)` も末尾呼び出しのまま運ぶ
        let flow = match value {
            Some(v) => self.eval_t(v, env)?,
            None => Flow::Value(Value::Void),
        };
        self.returning = Some(flow);
        Err(Diagnostic::new(Code::ReturnOutside, e.line, e.col, "return".len()))
    }

    pub fn eval_t(&mut self, e: &Expr, env: &Env) -> R<Flow> {
        let v = match &e.kind {
            ExprKind::Void => Value::Void,
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::Int(n) => Value::Int(n.clone()),
            ExprKind::Float(f) => Value::Float(*f),
            ExprKind::Str(s) => Value::Str(s.clone()),
            ExprKind::Ident(n) => env
                .lookup(n)
                .ok_or_else(|| Diagnostic::runtime(format!("`{}` は定義されていません", n), e.line))?,
            ExprKind::List(items) => Value::list(self.eval_args(items, env)?),
            ExprKind::RecordLit { name, fields } => {
                let ty = self.resolve_type(name, env, e.line)?;
                let names = ty.fields.clone().ok_or_else(|| {
                    Diagnostic::runtime(
                        format!("`{}` はレコードではないので `{{ }}` で作れません", name),
                        e.line,
                    )
                })?;
                let mut vals: Vec<Option<Value>> = vec![None; names.len()];
                for (f, fe) in fields {
                    let i = names.iter().position(|n| n == f).ok_or_else(|| {
                        Diagnostic::runtime(format!("{} にフィールド `{}` はありません", name, f), e.line)
                    })?;
                    vals[i] = Some(self.eval(fe, env)?);
                }
                let mut values = Vec::with_capacity(names.len());
                for (i, (n, v)) in names.iter().zip(vals).enumerate() {
                    values.push(match v {
                        Some(v) => v,
                        // `?wings` は省略すると void
                        None if ty.optional.get(i).copied().unwrap_or(false) => Value::Void,
                        None => {
                            return Err(Diagnostic::runtime(
                                format!("{} のフィールド `{}` がありません", name, n),
                                e.line,
                            ));
                        }
                    });
                }
                Value::record(ty, values)
            }
            ExprKind::Unary { op, expr } => match op {
                UnOp::Not => Value::Bool(!self.eval_bool(expr, env, "`!` の対象")?),
                UnOp::Neg => {
                    let v = self.eval(expr, env)?;
                    self.arith(BinOp::Sub, &Value::Int(BigInt::zero()), &v, e.line)?
                }
            },
            ExprKind::Binary { op, lhs, rhs } => {
                let a = self.eval(lhs, env)?;
                let b = self.eval(rhs, env)?;
                match op {
                    BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
                        let o = self.compare(&a, &b, e.line)?;
                        Value::Bool(match op {
                            BinOp::Lt => o == Ordering::Less,
                            BinOp::Gt => o == Ordering::Greater,
                            BinOp::Le => o != Ordering::Greater,
                            _ => o != Ordering::Less,
                        })
                    }
                    _ => self.arith(*op, &a, &b, e.line)?,
                }
            }
            ExprKind::And(l, r) => {
                Value::Bool(self.eval_bool(l, env, "`&&` の左")? && self.eval_bool(r, env, "`&&` の右")?)
            }
            ExprKind::Or(l, r) => {
                Value::Bool(self.eval_bool(l, env, "`||` の左")? || self.eval_bool(r, env, "`||` の右")?)
            }
            ExprKind::Call { callee, args } => {
                let f = self.eval(callee, env)?;
                let args = self.eval_args(args, env)?;
                return Ok(Flow::Tail(f, args, e.line));
            }
            ExprKind::Member { recv, name, args, .. } => {
                let r = self.eval(recv, env)?;
                let f = match env.lookup_func(name) {
                    Some(f) => f,
                    None => {
                        let msg = match env.lookup_var(name) {
                            Some(v) if v.is_callable() => format!(
                                "`{}` は変数です。`.` で呼べるのは function / generic / method で宣言した関数だけです。`{}(x)` と書いてください",
                                name, name
                            ),
                            _ => format!(
                                "`{}` という関数はありません（`x.{}` は `{}(x)` の書き換えです）",
                                name, name, name
                            ),
                        };
                        return Err(Diagnostic::runtime(msg, e.line));
                    }
                };
                let mut all = Vec::with_capacity(args.len() + 1);
                all.push(r);
                for a in args {
                    all.push(self.eval(a, env)?);
                }
                return Ok(Flow::Tail(f, all, e.line));
            }
            ExprKind::Index { target, index } => {
                let t = self.eval(target, env)?;
                let i = self.eval(index, env)?;
                crate::builtins::index(self, &t, &i, e.line)?
            }
            ExprKind::With { target, fields } => {
                let t = self.eval(target, env)?;
                let r = match t {
                    Value::Record(r) => r,
                    other => {
                        return Err(Diagnostic::runtime(
                            format!(
                                "`with` はレコードにだけ使えます（{} でした）",
                                self.type_of(&other).name
                            ),
                            e.line,
                        ));
                    }
                };
                let names = r.ty.fields.as_ref().unwrap();
                let mut values = r.values.clone();
                for (f, fe) in fields {
                    let i = names.iter().position(|n| n == f).ok_or_else(|| {
                        Diagnostic::runtime(format!("{} にフィールド `{}` はありません", r.ty.name, f), e.line)
                    })?;
                    values[i] = self.eval(fe, env)?;
                }
                Value::record(r.ty.clone(), values)
            }
            ExprKind::Is { expr, pat } => {
                let v = self.eval(expr, env)?;
                let mut binds = Vec::new();
                Value::Bool(self.match_pattern(pat, &v, env, &mut binds, e.line)?)
            }
            ExprKind::If { cond, then, els } => {
                return match self.eval_cond(cond, env)? {
                    Some(inner) => self.eval_t(then, &inner),
                    None => match els {
                        Some(x) => self.eval_t(x, env),
                        None => Ok(Flow::Value(Value::Void)),
                    },
                };
            }
            ExprKind::Block(stmts, tail) => return self.eval_block(stmts, tail, env),
            ExprKind::Lambda { params, body } => {
                Value::Closure(self.make_closure("(lambda)", Sig { params, ret: None }, body, env, e.line, true)?)
            }
            ExprKind::For { var, iter, body } => {
                let it = self.eval(iter, env)?;
                let items: Vec<Value> = match it {
                    Value::List(xs) => xs.to_vec(),
                    Value::Str(s) => s.chars().map(|c| Value::str(&c.to_string())).collect(),
                    other => {
                        return Err(Diagnostic::runtime(
                            format!("{} は `for` で回せません", self.type_of(&other).name),
                            e.line,
                        ));
                    }
                };
                for x in items {
                    let inner = Scope::new(Some(env.clone()));
                    inner.define(var, x, false);
                    self.eval(body, &inner)?;
                }
                Value::Void
            }
            ExprKind::While { cond, body } => {
                while let Some(inner) = self.eval_cond(cond, env)? {
                    self.eval(body, &inner)?;
                }
                Value::Void
            }
            ExprKind::Return(value) => return self.eval_return(value.as_deref(), e, env),
        };
        Ok(Flow::Value(v))
    }

    // ------------------------------------------------------------- numbers

    fn to_rat(v: &Value) -> Option<BigRational> {
        match v {
            Value::Int(n) => Some(BigRational::from_integer(n.clone())),
            Value::Rat(r) => Some(r.clone()),
            _ => None,
        }
    }

    pub fn arith(&self, op: BinOp, a: &Value, b: &Value, line: u32) -> R<Value> {
        use Value::*;
        let zero_div = || Diagnostic::runtime("0 で割りました", line);
        Ok(match (a, b) {
            (Int(x), Int(y)) => match op {
                BinOp::Add => Int(x + y),
                BinOp::Sub => Int(x - y),
                BinOp::Mul => Int(x * y),
                BinOp::Div => {
                    if y.is_zero() {
                        return Err(zero_div());
                    }
                    Value::rational(BigRational::new(x.clone(), y.clone()))
                }
                BinOp::Rem => {
                    if y.is_zero() {
                        return Err(zero_div());
                    }
                    Int(x % y)
                }
                _ => unreachable!(),
            },
            (Int(_) | Rat(_), Int(_) | Rat(_)) => {
                let (x, y) = (Self::to_rat(a).unwrap(), Self::to_rat(b).unwrap());
                match op {
                    BinOp::Add => Value::rational(x + y),
                    BinOp::Sub => Value::rational(x - y),
                    BinOp::Mul => Value::rational(x * y),
                    BinOp::Div => {
                        if y.is_zero() {
                            return Err(zero_div());
                        }
                        Value::rational(x / y)
                    }
                    BinOp::Rem => {
                        return Err(Diagnostic::runtime("`%` は Integer にだけ使えます", line));
                    }
                    _ => unreachable!(),
                }
            }
            (Int(_) | Rat(_) | Float(_), Int(_) | Rat(_) | Float(_)) => {
                let (x, y) = (a.to_f64().unwrap(), b.to_f64().unwrap());
                Float(match op {
                    BinOp::Add => x + y,
                    BinOp::Sub => x - y,
                    BinOp::Mul => x * y,
                    BinOp::Div => x / y,
                    BinOp::Rem => x % y,
                    _ => unreachable!(),
                })
            }
            (Str(x), Str(y)) if op == BinOp::Add => {
                let mut s = String::with_capacity(x.len() + y.len());
                s.push_str(x);
                s.push_str(y);
                Value::str(&s)
            }
            (List(x), List(y)) if op == BinOp::Add => {
                let mut v = x.to_vec();
                v.extend(y.iter().cloned());
                Value::list(v)
            }
            _ => {
                let sym = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    _ => "%",
                };
                let hint = if matches!((a, b), (Str(_), _) | (_, Str(_))) && op == BinOp::Add {
                    "。文字列にするには `x.toString()` を使ってください"
                } else {
                    ""
                };
                return Err(Diagnostic::runtime(
                    format!(
                        "`{}` は {} と {} には使えません{}",
                        sym,
                        self.type_of(a).name,
                        self.type_of(b).name,
                        hint
                    ),
                    line,
                ));
            }
        })
    }

    pub fn compare(&self, a: &Value, b: &Value, line: u32) -> R<Ordering> {
        use Value::*;
        match (a, b) {
            (Int(x), Int(y)) => Ok(x.cmp(y)),
            (Int(_) | Rat(_), Int(_) | Rat(_)) => Ok(Self::to_rat(a).unwrap().cmp(&Self::to_rat(b).unwrap())),
            (Int(_) | Rat(_) | Float(_), Int(_) | Rat(_) | Float(_)) => a
                .to_f64()
                .unwrap()
                .partial_cmp(&b.to_f64().unwrap())
                .ok_or_else(|| Diagnostic::runtime("NaN は比較できません", line)),
            (Str(x), Str(y)) => Ok(x.cmp(y)),
            _ => Err(Diagnostic::runtime(
                format!("{} と {} は比較できません", self.type_of(a).name, self.type_of(b).name),
                line,
            )),
        }
    }
}

/// 関数の引数と戻り値の型注釈
struct Sig<'a> {
    params: &'a [Param],
    ret: Option<&'a TypeExpr>,
}

/// 戻り値の型注釈の検査（末尾呼び出しの間、持ち歩く）
struct RetCheck {
    specs: Vec<Spec>,
    name: String,
    line: u32,
    module: Rc<str>,
}

impl RetCheck {
    fn of(c: &Closure) -> RetCheck {
        RetCheck {
            specs: c.ret.clone(),
            name: c.name.clone(),
            line: c.line,
            module: c.module.clone(),
        }
    }
}

pub fn spec_name(s: &Spec) -> String {
    match s {
        Spec::Any => "Any".into(),
        Spec::Void => "void".into(),
        Spec::Instance(t) => t.name.clone(),
        Spec::TypeOf(t) => format!("Type[{}]", t.name),
    }
}

/// 同じ条件・同じ修飾子のメソッドか（どちらを呼ぶか決められない）
pub fn same_method(a: &Method, b: &Method) -> bool {
    std::mem::discriminant(&a.qualifier) == std::mem::discriminant(&b.qualifier)
        && a.specs.len() == b.specs.len()
        && a.variadic == b.variadic
        && a.specs.iter().zip(&b.specs).all(|(x, y)| same_spec(x, y))
}

fn same_spec(a: &Spec, b: &Spec) -> bool {
    match (a, b) {
        (Spec::Any, Spec::Any) | (Spec::Void, Spec::Void) => true,
        (Spec::Instance(x), Spec::Instance(y)) | (Spec::TypeOf(x), Spec::TypeOf(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

pub fn type_expr_name(t: &TypeExpr) -> String {
    match t {
        TypeExpr::Any => "_".into(),
        TypeExpr::Void => "void".into(),
        TypeExpr::Named(n) => n.clone(),
        TypeExpr::Apply(n, args) => format!(
            "{}[{}]",
            n,
            args.iter().map(type_expr_name).collect::<Vec<_>>().join(", ")
        ),
        TypeExpr::Union(alts) => alts.iter().map(type_expr_name).collect::<Vec<_>>().join(" | "),
    }
}

// 未使用警告よけ（builtins から使う）
#[allow(dead_code)]
pub fn int_to_usize(n: &BigInt) -> Option<usize> {
    if n.is_negative() { None } else { n.to_usize() }
}

#[allow(dead_code)]
pub fn is_even(n: &BigInt) -> bool {
    n.is_even()
}
