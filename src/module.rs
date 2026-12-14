//! モジュール：1 ファイル = 1 モジュール。
//!
//! ```js
//! import corpse;                 // 標準ライブラリ
//! import 'honi';                 // import を書いたファイルから見た honi.csp
//! import 'honi' { find };        // 名前を絞る
//! export function find(x) { ... }
//! ```
//!
//! - 公開するのは `export` を付けた定義だけ。公開名は修飾なしで使える
//! - `conspire.base`（組み込みの型・関数・文字列ライブラリ）は暗黙に import される。
//!   明示的に import した名前の方が優先される（環境が 自分 → 明示的な import → conspire.base の順に並ぶ）
//! - 別々のモジュールから同じ名前が来たらエラー。同じ総称関数（あるモジュールの総称関数を
//!   import して型違いのメソッドを足し、公開し直したもの）は同じものなのでよい。
//!   別々に宣言された同じ名前の総称関数は、メソッドの型が違ってもエラー。
//!   ただしレコードのアクセサだけの総称関数（別々のレコードの同じフィールド名）は、import 先でまとめる
//! - 同じファイルの読み込み・実行は一回だけ。循環する import はエラー
//! - import は実行の前にまとめて読み込む（ファイルの途中に書いても先頭に書いたのと同じ）。
//!   依存先を読み込み・検査・実行してから、自分を検査・実行する
//! - マクロの export はまだ無い（マクロはファイルごと。`import corpse;` だけは別）

use crate::ast::*;
use crate::diag::Diagnostic;
use crate::interp::{Interp, R};
use crate::macros::MacroTable;
use crate::value::*;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

/// 暗黙に import される標準のモジュールの名前
pub const BASE: &str = "conspire.base";

/// 名前空間（Lisp-2 の折衷案：変数と関数は別）
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ns {
    Var,
    Func,
}

/// import した名前の出どころ
#[derive(Clone, Default)]
pub struct Origin {
    /// 同じモジュールを見分けるキー（正規化したパス、標準ライブラリはモジュール名。まとめたアクセサは空）
    pub key: String,
    /// エラーメッセージ用の表示名
    pub display: String,
}

/// import した名前の出どころ（名前空間, 名前）→ 出どころ
pub type Origins = HashMap<(Ns, String), Origin>;

/// 読み込み済みのモジュール
pub struct Module {
    /// 表示用の名前（パス）
    pub name: String,
    /// 一番外側の環境
    pub env: Env,
    /// 明示的に import した名前の環境（`env` の親）
    pub imports: Env,
    pub exports: Exports,
}

/// 公開した名前
#[derive(Clone, Default)]
pub struct Exports {
    pub vars: Vec<(String, Value)>,
    pub funcs: Vec<(String, Value)>,
    /// 公開したレコードと、そのアクセサ（フィールドと同じ名前の総称関数）
    pub records: Vec<(String, Vec<(String, Value)>)>,
}

/// 実行するファイル（`it.module`）を、import を読み込んでから検査して実行する。
/// REPL では `tail` に最後の式を渡すと、その値を返す
pub fn run_main(it: &mut Interp, stmts: &[Stmt], tail: Option<&Expr>) -> R<Value> {
    let dir = base_dir(Path::new(&*it.module));
    // 実行するファイルも「読み込み中」に入れておく（依存先から import し返したら循環）
    let key = canonical(Path::new(&*it.module)).filter(|_| Path::new(&*it.module).is_file());
    if let Some(k) = &key {
        it.loading.push((k.clone(), it.module.to_string()));
    }
    let imported = {
        let env = it.globals.clone();
        let imports = it.imports.clone();
        // 途中で失敗したら、この入力で入れた名前を全部取り消す（REPL で一部の名前だけ残らないように）
        let saved_vars = imports.vars.borrow().clone();
        let saved_funcs = imports.funcs.borrow().clone();
        let mut origins = std::mem::take(&mut it.main_origins);
        let saved_origins = origins.clone();
        let r = process_imports(it, stmts, &dir, &imports, &mut origins, Some(&env));
        if r.is_err() {
            *imports.vars.borrow_mut() = saved_vars;
            *imports.funcs.borrow_mut() = saved_funcs;
            origins = saved_origins;
        }
        it.main_origins = origins;
        r
    };
    if key.is_some() {
        it.loading.pop();
    }
    imported?;
    check_own_definitions(stmts, &it.imports, &it.main_origins)?;
    if it.static_check {
        crate::check::check(it, stmts, tail)?;
    }
    it.run_repl(stmts, tail)
}

/// import の先のファイル：`'honi'` → import を書いたファイルと同じ場所の `honi.csp`
fn file_path(dir: &Path, spec: &str) -> PathBuf {
    dir.join(format!("{}.csp", spec))
}

fn base_dir(file: &Path) -> PathBuf {
    match file.parent() {
        Some(p) => p.to_path_buf(),
        None => PathBuf::new(),
    }
}

/// 同じファイルを見分けるための名前。正規化できない環境（WASI など）では、
/// 今の場所からの絶対パスを字面で整理する
fn canonical(p: &Path) -> Option<String> {
    if let Ok(c) = std::fs::canonicalize(p) {
        return Some(c.to_string_lossy().into_owned());
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(p)
    };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out.to_string_lossy().into_owned())
}

/// 表示用のパス（`./` を取る）
fn display(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    s.strip_prefix("./").map(str::to_string).unwrap_or(s)
}

/// ファイルのモジュールを読み込む（済んでいればそれを返す）。(正規化したキー, 公開した名前)
fn load(it: &mut Interp, path: &Path, line: u32, col: u32) -> R<(String, Exports)> {
    let name = display(path);
    if !path.is_file() {
        return Err(Diagnostic::module(
            format!("import するファイル `{}` が見つかりません", name),
            line,
            col,
        ));
    }
    let key = canonical(path).unwrap_or_else(|| name.clone());
    if let Some(m) = it.modules.get(&key) {
        return Ok((key, m.exports.clone()));
    }
    if let Some(i) = it.loading.iter().position(|(k, _)| *k == key) {
        let mut chain: Vec<String> = it.loading[i..].iter().map(|(_, n)| n.clone()).collect();
        chain.push(name.clone());
        return Err(Diagnostic::module(
            format!("import が循環しています：{}", chain.join(" → ")),
            line,
            col,
        ));
    }
    let src = std::fs::read_to_string(path)
        .map_err(|e| Diagnostic::module(format!("`{}` を読めません: {}", name, e), line, col))?;
    it.loading.push((key.clone(), name.clone()));
    let r = load_source(it, path, &name, &src);
    it.loading.pop();
    let m = r.map_err(|d| d.in_file(&name))?;
    let exports = m.exports.clone();
    it.modules.insert(key.clone(), m);
    Ok((key, exports))
}

fn load_source(it: &mut Interp, path: &Path, name: &str, src: &str) -> R<Module> {
    let toks = crate::lexer::tokenize(src)?;
    // マクロはファイルごと（マクロの export はまだ無い）
    let stmts = crate::parser::parse_program_with(toks, MacroTable::new())?;
    let imports = Scope::new(Some(it.prelude.clone()));
    let env = Scope::new(Some(imports.clone()));
    let mut origins = Origins::new();
    process_imports(it, &stmts, &base_dir(path), &imports, &mut origins, None)?;
    check_own_definitions(&stmts, &imports, &origins)?;

    // このモジュールを「今のモジュール」にして検査・実行する
    let saved_globals = std::mem::replace(&mut it.globals, env.clone());
    let saved_module = std::mem::replace(&mut it.module, Rc::from(name));
    let r = (|| {
        if it.static_check {
            crate::check::check(it, &stmts, None)?;
        }
        it.run(&stmts)
    })();
    it.globals = saved_globals;
    it.module = saved_module;
    r?;

    Ok(Module {
        name: name.to_string(),
        exports: collect_exports(&stmts, &env),
        env,
        imports,
    })
}

/// 実行し終えたモジュールから、export した名前の値を集める
fn collect_exports(stmts: &[Stmt], env: &Env) -> Exports {
    let mut ex = Exports::default();
    fn push(list: &mut Vec<(String, Value)>, name: &str, v: Option<Value>) {
        if let Some(v) = v
            && !list.iter().any(|(n, _)| n == name)
        {
            list.push((name.to_string(), v));
        }
    }
    for s in stmts {
        let mut s = s;
        while let Stmt::Unchecked { stmt, .. } = s {
            s = stmt;
        }
        let Stmt::Export { stmt, .. } = s else { continue };
        let mut inner: &Stmt = stmt;
        while let Stmt::Unchecked { stmt, .. } = inner {
            inner = stmt;
        }
        match inner {
            Stmt::Let { name, .. } => push(&mut ex.vars, name, env.lookup_var(name)),
            Stmt::Function { name, .. } | Stmt::Generic { name, .. } | Stmt::Method { name, .. } => {
                push(&mut ex.funcs, name, env.lookup_func(name))
            }
            Stmt::Record { name, .. } => {
                let ty = env.lookup_var(name);
                let fields = match &ty {
                    Some(Value::Type(t)) => t.fields.clone().unwrap_or_default(),
                    _ => vec![],
                };
                push(&mut ex.vars, name, ty);
                if !ex.records.iter().any(|(n, _)| n == name) {
                    let accessors = fields
                        .iter()
                        .filter_map(|f| env.lookup_func(f).map(|v| (f.clone(), v)))
                        .collect();
                    ex.records.push((name.clone(), accessors));
                }
            }
            _ => {}
        }
    }
    ex
}

/// `conspire.base` が公開している名前（prelude の中身すべて）
fn base_exports(it: &Interp) -> Exports {
    let mut ex = Exports::default();
    let mut vars: Vec<_> = it
        .prelude
        .vars
        .borrow()
        .iter()
        .map(|(k, b)| (k.clone(), b.value.clone()))
        .collect();
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    let mut funcs: Vec<_> = it
        .prelude
        .funcs
        .borrow()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    funcs.sort_by(|a, b| a.0.cmp(&b.0));
    ex.vars = vars;
    ex.funcs = funcs;
    ex
}

/// 文の列の一番外側にある import をすべて読み込み、`imports` に名前を入れる。
/// `own` は REPL / 実行するファイルの環境（前の入力で定義した名前とぶつからないか見る）
fn process_imports(
    it: &mut Interp,
    stmts: &[Stmt],
    dir: &Path,
    imports: &Env,
    origins: &mut Origins,
    own: Option<&Env>,
) -> R<()> {
    for s in stmts {
        let Stmt::Import {
            module,
            names,
            line,
            col,
        } = s
        else {
            continue;
        };
        let (from, exports) = match module {
            ModRef::Std(n) if n == "corpse" || n == "interrogate" => {
                // corpse はマクロ（`class`）だけ。読み込みはパーサーが済ませている。
                // interrogate（`.WHAT` など）は今は import なしで使える
                let known: &[&str] = if n == "corpse" {
                    &["class"]
                } else {
                    &["WHAT", "WHO", "WHERE", "HOW"]
                };
                for (name, l, c) in names.iter().flatten() {
                    if !known.contains(&crate::macros::strip(name)) {
                        return Err(Diagnostic::module(
                            format!("{} は `{}` を export していません", n, name),
                            *l,
                            *c,
                        ));
                    }
                }
                continue;
            }
            ModRef::Std(n) if n == BASE => (
                Origin {
                    key: BASE.to_string(),
                    display: BASE.to_string(),
                },
                base_exports(it),
            ),
            ModRef::Std(n) => {
                return Err(Diagnostic::module(
                    format!(
                        "標準ライブラリに `{}` というモジュールはありません（ファイルなら `import '{}';` と書きます）",
                        n, n
                    ),
                    *line,
                    *col,
                ));
            }
            ModRef::File(spec) => {
                let path = file_path(dir, spec);
                let (key, ex) = load(it, &path, *line, *col)?;
                (
                    Origin {
                        key,
                        display: display(&path),
                    },
                    ex,
                )
            }
        };
        // 入れる名前を選ぶ
        let mut chosen: Vec<(Ns, String, Value)> = vec![];
        match names {
            None => {
                chosen.extend(exports.vars.iter().map(|(n, v)| (Ns::Var, n.clone(), v.clone())));
                chosen.extend(exports.funcs.iter().map(|(n, v)| (Ns::Func, n.clone(), v.clone())));
                for (_, acc) in &exports.records {
                    chosen.extend(acc.iter().map(|(n, v)| (Ns::Func, n.clone(), v.clone())));
                }
            }
            Some(list) => {
                for (name, l, c) in list {
                    let name = crate::macros::strip(name).to_string();
                    let mut found = false;
                    if let Some((_, v)) = exports.vars.iter().find(|(n, _)| *n == name) {
                        chosen.push((Ns::Var, name.clone(), v.clone()));
                        found = true;
                    }
                    if let Some((_, v)) = exports.funcs.iter().find(|(n, _)| *n == name) {
                        chosen.push((Ns::Func, name.clone(), v.clone()));
                        found = true;
                    }
                    // レコードを import したら、アクセサも一緒に入れる（`p.name` が書けるように）
                    if let Some((_, acc)) = exports.records.iter().find(|(n, _)| *n == name) {
                        chosen.extend(acc.iter().map(|(n, v)| (Ns::Func, n.clone(), v.clone())));
                    }
                    if !found {
                        return Err(Diagnostic::module(
                            format!("{} は `{}` を export していません", module.display(), name),
                            *l,
                            *c,
                        ));
                    }
                }
            }
        }
        for (ns, name, v) in chosen {
            bind(imports, origins, own, ns, &name, v, &from, *line, *col)?;
        }
    }
    Ok(())
}

/// レコードのアクセサだけでできた総称関数か
fn accessors_only(g: &Gc<Generic>) -> bool {
    let ms = g.methods.borrow();
    !ms.is_empty() && ms.iter().all(|m| matches!(m.imp, Imp::Accessor(_)))
}

/// 別々のモジュールを経由しても同じ実体か（import した総称関数にメソッドを足して公開し直した場合など）
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Generic(x), Value::Generic(y)) => Gc::ptr_eq(x, y),
        (Value::Closure(x), Value::Closure(y)) => Gc::ptr_eq(x, y),
        (Value::Type(x), Value::Type(y)) => Rc::ptr_eq(x, y),
        (Value::Record(x), Value::Record(y)) => Gc::ptr_eq(x, y),
        (Value::List(x), Value::List(y)) => Gc::ptr_eq(x, y),
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn bind(
    imports: &Env,
    origins: &mut Origins,
    own: Option<&Env>,
    ns: Ns,
    name: &str,
    v: Value,
    from: &Origin,
    line: u32,
    col: u32,
) -> R<()> {
    let existing = match ns {
        Ns::Var => imports.vars.borrow().get(name).map(|b| b.value.clone()),
        Ns::Func => imports.funcs.borrow().get(name).cloned(),
    };
    if let Some(old) = existing {
        let other = origins.get(&(ns, name.to_string())).cloned().unwrap_or_default();
        // 同じモジュールを二度 import した（プリミティブ定数も含む）、または同じ実体の再公開なら衝突ではない
        if (!other.key.is_empty() && other.key == from.key) || same_value(&old, &v) {
            return Ok(());
        }
        // レコードのアクセサだけの総称関数は例外：別々のモジュールの同じフィールド名（`Bird` と `Dog` の `name`）は
        // 一つにまとめる（2026-12-14 利用者の決定）。まとめた総称関数はこの import 先にだけ置き、元のモジュールは変えない
        if let (Value::Generic(a), Value::Generic(b)) = (&old, &v)
            && accessors_only(a)
            && accessors_only(b)
        {
            let g = Generic::new(name, false, a.line, a.module.clone());
            {
                let mut ms = g.methods.borrow_mut();
                for m in a.methods.borrow().iter().chain(b.methods.borrow().iter()) {
                    if !ms.iter().any(|o| crate::interp::same_method(o, m)) {
                        ms.push(m.clone());
                    }
                }
            }
            imports.define_func(name, Value::Generic(g));
            origins.insert(
                (ns, name.to_string()),
                Origin {
                    key: String::new(),
                    display: format!("{} と {}", other.display, from.display),
                },
            );
            return Ok(());
        }
        return Err(Diagnostic::module(
            format!(
                "`{}` が {} と {} の両方から import されています。`import ... {{ 名前 }}` で絞ってください",
                name, other.display, from.display
            ),
            line,
            col,
        ));
    }
    // REPL：前の入力で自分で定義した名前は、後から import した名前より優先されてしまうので止める
    if let Some(env) = own {
        let mine = match ns {
            Ns::Var => env.vars.borrow().contains_key(name),
            Ns::Func => env.funcs.borrow().contains_key(name),
        };
        if mine {
            return Err(Diagnostic::module(
                format!(
                    "`{}` はもう定義されているので、{} から import できません",
                    name, from.display
                ),
                line,
                col,
            ));
        }
    }
    match ns {
        Ns::Var => imports.define(name, v, false),
        Ns::Func => imports.define_func(name, v),
    }
    origins.insert((ns, name.to_string()), from.clone());
    Ok(())
}

/// 自分の一番外側の定義が、import した名前とぶつかっていないか
fn check_own_definitions(stmts: &[Stmt], imports: &Env, origins: &Origins) -> R<()> {
    for s in stmts {
        let mut s = s;
        while let Stmt::Unchecked { stmt, .. } = s {
            s = stmt;
        }
        let (inner, _line, col) = match s {
            Stmt::Export { stmt, line, col } => (&**stmt, *line, *col),
            other => (other, 0, 0),
        };
        let mut inner = inner;
        while let Stmt::Unchecked { stmt, .. } = inner {
            inner = stmt;
        }
        let (ns, name, line, col) = match inner {
            Stmt::Let {
                name, line: l, col: c, ..
            } => (Ns::Var, name, *l, *c),
            Stmt::Record { name, line: l, .. } => (Ns::Var, name, *l, col),
            Stmt::Function { name, line: l, .. } => (Ns::Func, name, *l, col),
            _ => continue,
        };
        let taken = match ns {
            Ns::Var => imports.vars.borrow().contains_key(name),
            Ns::Func => imports.funcs.borrow().contains_key(name),
        };
        if taken {
            let from = origins
                .get(&(ns, name.clone()))
                .map(|o| o.display.as_str())
                .unwrap_or("");
            return Err(Diagnostic::module(
                format!(
                    "`{}` は {} から import しているので、同じ名前を定義できません。import を `{{ ... }}` で絞るか、名前を変えてください",
                    name, from
                ),
                line,
                col,
            ));
        }
    }
    Ok(())
}
