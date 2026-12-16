//! マクロ（Rust の `macro_rules!` 方式）。
//!
//! ```js
//! macro unless {
//!   ($cond:expr $body:block) => { if !$cond $body }
//! }
//!
//! unless done { console.log('まだ'); }
//! ```
//!
//! - マクロはトークンの列を受け取り、トークンの列を返す。`{}` `()` `[]` の対応はパーサーが保証する
//! - 呼び出しに印はない（`!` は識別子の末尾に取られているので Rust の `foo!()` は使えない）。
//!   マクロの名前の後ろのどこまでが引数かは、当てはまった規則のパターンが決める（Sweet.js と同じ）
//! - 展開はパーサーが読みながら行う（`Parser::expand_macros`）。ここには定義・照合・書き出しを置く
//! - 衛生：テンプレートから来た識別子には展開ごとの印（`名前·3`）を付けておき、
//!   構文木ができてから `hygiene` で整理する。テンプレートが持ち込んだ束縛
//!   （`let`、引数、パターン）は印付きのまま残るので、呼び出し側の名前を捕まえない。
//!   束縛されていない印付きの名前と、関数・レコード・フィールドなどの名前は印を外す

use crate::ast::*;
use crate::diag::Diagnostic;
use crate::lexer::{Tok, Token};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type PResult<T> = Result<T, Diagnostic>;

/// 衛生の印。字句解析では識別子に入らない文字を使う
pub const MARK: char = '·';

/// 印を外した名前
pub fn strip(s: &str) -> &str {
    match s.find(MARK) {
        Some(i) => &s[..i],
        None => s,
    }
}

/// 文章の中の印（`x·3` の `·3`）を消す。診断に印を見せないため
pub fn strip_marks_in(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == MARK {
            while chars.peek().is_some_and(|d| d.is_ascii_digit()) {
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn has_mark(s: &str) -> bool {
    s.contains(MARK)
}

/// 断片の種類（`$x:expr` の `expr`）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Frag {
    Ident,
    Expr,
    Type,
    Block,
    Tt,
    Literal,
}

impl Frag {
    fn from_name(s: &str) -> Option<Frag> {
        Some(match s {
            "ident" => Frag::Ident,
            "expr" => Frag::Expr,
            "type" | "ty" => Frag::Type,
            "block" => Frag::Block,
            "tt" => Frag::Tt,
            "literal" => Frag::Literal,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RepOp {
    /// `*`：0 回以上
    Star,
    /// `+`：1 回以上
    Plus,
}

/// パターン（規則の左辺）の要素
#[derive(Debug, Clone)]
pub enum Matcher {
    Tok(Tok),
    Frag(String, Frag),
    Rep(Vec<Matcher>, Option<Tok>, RepOp),
}

/// テンプレート（規則の右辺）の要素
#[derive(Debug, Clone)]
pub enum Tmpl {
    Tok(Token),
    Var(String, u32, u32),
    Rep(Vec<Tmpl>, Option<Token>, RepOp),
}

#[derive(Debug)]
pub struct Rule {
    pub matcher: Vec<Matcher>,
    pub template: Vec<Tmpl>,
}

#[derive(Debug)]
pub struct MacroDef {
    pub name: String,
    pub rules: Vec<Rule>,
    pub line: u32,
}

/// 定義済みのマクロ。REPL では入力をまたいで覚えておくので、インタプリタが持つ
#[derive(Default)]
pub struct MacroTable {
    defs: RefCell<HashMap<String, Rc<MacroDef>>>,
    /// 展開ごとの印の番号
    counter: Cell<u64>,
    /// 一回の読み込みで展開した回数（止まらない再帰の検出）
    pub expansions: Cell<usize>,
    /// corpse を読み込んだか
    pub corpse_loaded: Cell<bool>,
}

/// 一回の読み込みで展開してよい回数
pub const MAX_EXPANSIONS: usize = 100_000;

/// 展開の入れ子の深さの上限（Rust の recursion_limit と同じ 128）。
/// パーサーは再帰下降なので、これがないと `[f]` に展開される `f` でスタックがあふれる
pub const MAX_DEPTH: usize = 128;

impl MacroTable {
    pub fn new() -> Rc<MacroTable> {
        Rc::new(MacroTable::default())
    }
    pub fn get(&self, name: &str) -> Option<Rc<MacroDef>> {
        self.defs.borrow().get(strip(name)).cloned()
    }
    pub fn define(&self, def: MacroDef) {
        self.defs.borrow_mut().insert(def.name.clone(), Rc::new(def));
    }
    pub fn fresh_mark(&self) -> u64 {
        let n = self.counter.get() + 1;
        self.counter.set(n);
        n
    }
}

/// corpse：なんちゃって CLOS。`class` はここで定義したマクロ
pub const CORPSE_SRC: &str = include_str!("../lib/corpse.csp");

// ------------------------------------------------------------- definitions

pub fn is_open(t: &Tok) -> bool {
    matches!(t, Tok::LParen | Tok::LBrace | Tok::LBracket)
}

pub fn is_close(t: &Tok) -> bool {
    matches!(t, Tok::RParen | Tok::RBrace | Tok::RBracket)
}

/// toks[start] が開き括弧のとき、対応する閉じ括弧の位置
pub fn matching_close(toks: &[Token], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in toks.iter().enumerate().skip(start) {
        if is_open(&t.tok) {
            depth += 1;
        } else if is_close(&t.tok) {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        } else if t.tok == Tok::Eof {
            return None;
        }
    }
    None
}

fn dollar(t: &Tok) -> Option<&str> {
    match t {
        Tok::Ident(s) if s.starts_with('$') => Some(&s[1..]),
        _ => None,
    }
}

/// `$( ... ) sep? op` の `)` の後ろを読む。(区切り, 演算子, 次の位置)
fn rep_suffix(toks: &[Token], i: usize) -> PResult<(Option<Token>, RepOp, usize)> {
    let op_of = |t: &Tok| match t {
        Tok::Star => Some(RepOp::Star),
        Tok::Plus => Some(RepOp::Plus),
        _ => None,
    };
    let at = |j: usize| toks.get(j);
    match at(i) {
        Some(t) if op_of(&t.tok).is_some() => Ok((None, op_of(&t.tok).unwrap(), i + 1)),
        Some(sep) if !is_open(&sep.tok) && !is_close(&sep.tok) => match at(i + 1) {
            Some(t) if op_of(&t.tok).is_some() => Ok((Some(sep.clone()), op_of(&t.tok).unwrap(), i + 2)),
            _ => Err(Diagnostic::syntax(
                "`$( ... )` の後には `*` か `+`（前に区切りを一つ置ける）が必要です",
                sep.line,
                sep.col,
            )),
        },
        Some(t) => Err(Diagnostic::syntax(
            "`$( ... )` の後には `*` か `+` が必要です",
            t.line,
            t.col,
        )),
        None => {
            let t = &toks[i - 1];
            Err(Diagnostic::syntax(
                "`$( ... )` の後には `*` か `+` が必要です",
                t.line,
                t.col,
            ))
        }
    }
}

pub fn parse_matcher(toks: &[Token]) -> PResult<Vec<Matcher>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        match dollar(&t.tok) {
            Some("") if matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::LParen)) => {
                let close = matching_close(toks, i + 1)
                    .ok_or_else(|| Diagnostic::syntax("`$(` が閉じられていません", t.line, t.col))?;
                let inner = parse_matcher(&toks[i + 2..close])?;
                let (sep, op, next) = rep_suffix(toks, close + 1)?;
                out.push(Matcher::Rep(inner, sep.map(|s| s.tok), op));
                i = next;
            }
            Some("") => return Err(Diagnostic::syntax("`$` の後には名前か `(` が必要です", t.line, t.col)),
            Some(name) => {
                let kind = match (toks.get(i + 1).map(|t| &t.tok), toks.get(i + 2).map(|t| &t.tok)) {
                    (Some(Tok::Colon), Some(Tok::Ident(k))) => Frag::from_name(k).ok_or_else(|| {
                        Diagnostic::syntax(
                            &format!(
                                "知らない断片の種類です: `{}`（ident / expr / type / block / tt / literal）",
                                k
                            ),
                            toks[i + 2].line,
                            toks[i + 2].col,
                        )
                    })?,
                    _ => {
                        return Err(Diagnostic::syntax(
                            &format!("`${}` には種類が必要です（`${}:expr` など）", name, name),
                            t.line,
                            t.col,
                        ));
                    }
                };
                out.push(Matcher::Frag(name.to_string(), kind));
                i += 3;
            }
            None => {
                out.push(Matcher::Tok(t.tok.clone()));
                i += 1;
            }
        }
    }
    Ok(out)
}

pub fn parse_template(toks: &[Token]) -> PResult<Vec<Tmpl>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        match dollar(&t.tok) {
            Some("") if matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::LParen)) => {
                let close = matching_close(toks, i + 1)
                    .ok_or_else(|| Diagnostic::syntax("`$(` が閉じられていません", t.line, t.col))?;
                let inner = parse_template(&toks[i + 2..close])?;
                let (sep, op, next) = rep_suffix(toks, close + 1)?;
                out.push(Tmpl::Rep(inner, sep, op));
                i = next;
            }
            Some("") => return Err(Diagnostic::syntax("`$` の後には名前か `(` が必要です", t.line, t.col)),
            Some(name) => {
                out.push(Tmpl::Var(name.to_string(), t.line, t.col));
                i += 1;
            }
            None => {
                out.push(Tmpl::Tok(t.clone()));
                i += 1;
            }
        }
    }
    Ok(out)
}

fn matcher_vars(ms: &[Matcher], out: &mut Vec<(String, usize)>, depth: usize) {
    for m in ms {
        match m {
            Matcher::Frag(n, _) => out.push((n.clone(), depth)),
            Matcher::Rep(inner, _, _) => matcher_vars(inner, out, depth + 1),
            Matcher::Tok(_) => {}
        }
    }
}

fn template_vars(ts: &[Tmpl], out: &mut Vec<(String, u32, u32)>) {
    for t in ts {
        match t {
            Tmpl::Var(n, l, c) => out.push((n.clone(), *l, *c)),
            Tmpl::Rep(inner, _, _) => template_vars(inner, out),
            Tmpl::Tok(_) => {}
        }
    }
}

fn matcher_balanced(ms: &[Matcher], stack: &mut Vec<Tok>) -> bool {
    for m in ms {
        match m {
            Matcher::Tok(t) if is_open(t) => stack.push(t.clone()),
            Matcher::Tok(t) if is_close(t) => {
                let want = match t {
                    Tok::RParen => Tok::LParen,
                    Tok::RBrace => Tok::LBrace,
                    _ => Tok::LBracket,
                };
                if stack.pop() != Some(want) {
                    return false;
                }
            }
            Matcher::Rep(inner, _, _) => {
                let mut sub = Vec::new();
                if !matcher_balanced(inner, &mut sub) || !sub.is_empty() {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// 定義の時点で分かる間違いを見つける（テンプレートで知らない変数を使っている、など）
pub fn check_rule(rule: &Rule) -> PResult<()> {
    // パターンの括弧の対応が取れていれば、呼び出しの引数が外側の括弧を越えることはない
    let mut stack = Vec::new();
    if !matcher_balanced(&rule.matcher, &mut stack) || !stack.is_empty() {
        return Err(Diagnostic::syntax("パターンの括弧の対応が取れていません", 0, 0));
    }
    let mut vars = Vec::new();
    matcher_vars(&rule.matcher, &mut vars, 0);
    let mut seen = HashSet::new();
    for (n, _) in &vars {
        if !seen.insert(n.clone()) {
            return Err(Diagnostic::syntax(
                &format!("パターンの中で `${}` を二回使っています", n),
                0,
                0,
            ));
        }
    }
    let mut used = Vec::new();
    template_vars(&rule.template, &mut used);
    for (n, l, c) in used {
        if !seen.contains(&n) {
            return Err(Diagnostic::syntax(
                &format!("`${}` はパターンで捕まえていません", n),
                l,
                c,
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- matching

/// 照合で捕まえたもの
#[derive(Debug, Clone)]
pub enum Binding {
    /// 捕まえたトークン。`expr` は書き出すときに `( )` で包む
    One(Vec<Token>, bool),
    /// 繰り返しの中で捕まえたもの
    Many(Vec<Binding>),
}

pub type Bindings = HashMap<String, Binding>;

pub fn tok_eq(a: &Tok, b: &Tok) -> bool {
    match (a, b) {
        (Tok::Ident(x), Tok::Ident(y)) => strip(x) == strip(y),
        _ => a == b,
    }
}

/// 繰り返しの中の変数を、回数ぶんの `Many` にまとめる
pub fn collect_rep(inner: &[Matcher], iters: Vec<Bindings>, out: &mut Bindings) {
    let mut vars = Vec::new();
    matcher_vars(inner, &mut vars, 0);
    let mut iters = iters;
    for (name, _) in vars {
        let items = iters
            .iter_mut()
            .map(|b| b.remove(&name).unwrap_or(Binding::Many(vec![])))
            .collect();
        out.insert(name, Binding::Many(items));
    }
}

// --------------------------------------------------------------- expanding

/// 識別子のうち、印を付けないもの（文脈で意味が決まる言葉）
const UNMARKED: &[&str] = &["_", "pure", "before", "after", "around", "macro"];

struct Writer<'a> {
    mark: u64,
    line: u32,
    col: u32,
    binds: &'a Bindings,
    out: Vec<Token>,
}

fn lookup<'b>(b: &'b Binding, path: &[usize]) -> Option<&'b Binding> {
    let mut cur = b;
    for &i in path {
        match cur {
            Binding::Many(items) => cur = items.get(i)?,
            Binding::One(..) => return Some(cur),
        }
    }
    Some(cur)
}

impl Writer<'_> {
    fn write(&mut self, ts: &[Tmpl], path: &mut Vec<usize>) -> PResult<()> {
        for t in ts {
            match t {
                Tmpl::Tok(tok) => {
                    let tok = match &tok.tok {
                        Tok::Ident(s) if !UNMARKED.contains(&strip(s)) => {
                            Tok::Ident(format!("{}{}{}", strip(s), MARK, self.mark))
                        }
                        other => other.clone(),
                    };
                    self.out.push(Token {
                        tok,
                        line: self.line,
                        col: self.col,
                    });
                }
                Tmpl::Var(name, l, c) => {
                    let b = self.binds.get(name).and_then(|b| lookup(b, path));
                    match b {
                        Some(Binding::One(toks, wrap)) => {
                            let (line, col) = toks.first().map_or((self.line, self.col), |t| (t.line, t.col));
                            if *wrap {
                                self.out.push(Token {
                                    tok: Tok::LParen,
                                    line,
                                    col,
                                });
                            }
                            self.out.extend(toks.iter().cloned());
                            if *wrap {
                                self.out.push(Token {
                                    tok: Tok::RParen,
                                    line,
                                    col,
                                });
                            }
                        }
                        Some(Binding::Many(_)) => {
                            return Err(Diagnostic::syntax(
                                &format!("`${}` は繰り返し `$( ... )*` の中で使ってください", name),
                                *l,
                                *c,
                            ));
                        }
                        None => {
                            return Err(Diagnostic::syntax(
                                &format!("`${}` はパターンで捕まえていません", name),
                                *l,
                                *c,
                            ));
                        }
                    }
                }
                Tmpl::Rep(inner, sep, _) => {
                    let mut vars = Vec::new();
                    template_vars(inner, &mut vars);
                    let mut count: Option<usize> = None;
                    for (n, l, c) in &vars {
                        if let Some(Binding::Many(items)) = self.binds.get(n).and_then(|b| lookup(b, path)) {
                            match count {
                                None => count = Some(items.len()),
                                Some(k) if k != items.len() => {
                                    return Err(Diagnostic::syntax(
                                        &format!(
                                            "繰り返しの回数が合いません（`${}` は {} 回、ほかは {} 回）",
                                            n,
                                            items.len(),
                                            k
                                        ),
                                        *l,
                                        *c,
                                    ));
                                }
                                _ => {}
                            }
                        }
                    }
                    let Some(count) = count else {
                        return Err(Diagnostic::syntax(
                            "`$( ... )*` の中に、繰り返しで捕まえた変数がありません",
                            self.line,
                            self.col,
                        ));
                    };
                    for k in 0..count {
                        if k > 0
                            && let Some(s) = sep
                        {
                            self.out.push(Token {
                                tok: s.tok.clone(),
                                line: self.line,
                                col: self.col,
                            });
                        }
                        path.push(k);
                        self.write(inner, path)?;
                        path.pop();
                    }
                }
            }
        }
        Ok(())
    }
}

/// テンプレートを書き出す。テンプレートから来た識別子には印 `mark` を付け、
/// 位置は呼び出しの位置（line, col）にする
pub fn transcribe(template: &[Tmpl], binds: &Bindings, mark: u64, line: u32, col: u32) -> PResult<Vec<Token>> {
    let mut w = Writer {
        mark,
        line,
        col,
        binds,
        out: Vec::new(),
    };
    w.write(template, &mut Vec::new())?;
    Ok(w.out)
}

// ----------------------------------------------------------------- hygiene

/// 名前の役割
#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// 変数を束縛する（`let`、引数、パターン）
    Binder,
    /// 名前を参照する
    Ref,
    /// 関数・レコード・フィールド・型などの名前。衛生の対象外（Rust の macro_rules と同じ）
    Item,
}

/// 構文木の印を整理する。
///
/// - 束縛される印付きの名前（`tmp·3`）はそのまま残す。印は展開ごとに違うので、
///   呼び出し側の `tmp` とも、別の展開の `tmp` ともぶつからない
/// - それ以外の印付きの名前は印を外す（呼び出し側から見える名前を指す）
pub fn hygiene(stmts: &mut [Stmt]) {
    let mut bound = HashSet::new();
    let mut collect = |s: &mut String, r: Role| {
        if r == Role::Binder && has_mark(s) {
            bound.insert(s.clone());
        }
    };
    for s in stmts.iter_mut() {
        walk_stmt(s, &mut collect);
    }
    let mut fix = |s: &mut String, r: Role| {
        if has_mark(s) && (r == Role::Item || !bound.contains(s.as_str())) {
            *s = strip(s).to_string();
        }
    };
    for s in stmts.iter_mut() {
        walk_stmt(s, &mut fix);
    }
}

fn walk_type(t: &mut TypeExpr, f: &mut impl FnMut(&mut String, Role)) {
    match t {
        TypeExpr::Any | TypeExpr::Void => {}
        TypeExpr::Named(n) => f(n, Role::Item),
        TypeExpr::Apply(n, args) => {
            f(n, Role::Item);
            for a in args {
                walk_type(a, f);
            }
        }
        TypeExpr::Union(alts) => {
            for a in alts {
                walk_type(a, f);
            }
        }
    }
}

fn walk_params(ps: &mut [Param], f: &mut impl FnMut(&mut String, Role)) {
    for p in ps {
        f(&mut p.name, Role::Binder);
        walk_type(&mut p.ty, f);
    }
}

fn walk_pattern(p: &mut Pattern, f: &mut impl FnMut(&mut String, Role)) {
    match p {
        Pattern::Wildcard | Pattern::Void => {}
        Pattern::Bind(n) => f(n, Role::Binder),
        Pattern::Literal(e) => walk_expr(e, f),
        Pattern::Type { ty, bind, fields } => {
            walk_type(ty, f);
            if let Some(b) = bind {
                f(b, Role::Binder);
            }
            for (name, sub) in fields.iter_mut().flatten() {
                f(name, Role::Item);
                walk_pattern(sub, f);
            }
        }
        Pattern::List { items, rest } => {
            for i in items {
                walk_pattern(i, f);
            }
            if let Some(r) = rest {
                f(r, Role::Binder);
            }
        }
    }
}

fn walk_body(e: &mut Rc<Expr>, f: &mut impl FnMut(&mut String, Role)) {
    walk_expr(Rc::make_mut(e), f);
}

fn walk_stmt(s: &mut Stmt, f: &mut impl FnMut(&mut String, Role)) {
    match s {
        Stmt::Let { name, ty, value, .. } => {
            walk_expr(value, f);
            f(name, Role::Binder);
            if let Some(t) = ty {
                walk_type(t, f);
            }
        }
        Stmt::Assign { name, value, .. } => {
            f(name, Role::Ref);
            walk_expr(value, f);
        }
        Stmt::SetMember { recv, name, value, .. } => {
            walk_expr(recv, f);
            f(name, Role::Item);
            walk_expr(value, f);
        }
        Stmt::Function {
            name,
            params,
            ret,
            body,
            ..
        } => {
            f(name, Role::Item);
            walk_params(params, f);
            if let Some(t) = ret {
                walk_type(t, f);
            }
            walk_body(body, f);
        }
        Stmt::Generic { name, params, .. } => {
            f(name, Role::Item);
            for p in params {
                f(p, Role::Item);
            }
        }
        Stmt::Method {
            name,
            params,
            ret,
            body,
            ..
        } => {
            f(name, Role::Item);
            walk_params(params, f);
            if let Some(t) = ret {
                walk_type(t, f);
            }
            walk_body(body, f);
        }
        Stmt::Record {
            name, parent, fields, ..
        } => {
            f(name, Role::Item);
            if let Some(p) = parent {
                f(p, Role::Item);
            }
            for p in fields {
                f(&mut p.name, Role::Item);
                walk_type(&mut p.ty, f);
            }
        }
        Stmt::Import { names, .. } => {
            for (n, _, _) in names.iter_mut().flatten() {
                f(n, Role::Item);
            }
        }
        Stmt::Export { stmt, .. } => walk_stmt(stmt, f),
        Stmt::Expr(e) => walk_expr(e, f),
        Stmt::Unchecked { stmt, .. } => walk_stmt(stmt, f),
    }
}

fn walk_expr(e: &mut Expr, f: &mut impl FnMut(&mut String, Role)) {
    match &mut e.kind {
        ExprKind::Void | ExprKind::Bool(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) => {}
        ExprKind::Ident(n) => f(n, Role::Ref),
        ExprKind::List(xs) => {
            for x in xs {
                walk_expr(x, f);
            }
        }
        ExprKind::RecordLit { name, fields } => {
            f(name, Role::Ref);
            for (n, v) in fields {
                f(n, Role::Item);
                walk_expr(v, f);
            }
        }
        ExprKind::Unary { expr, .. } => walk_expr(expr, f),
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::And(lhs, rhs) | ExprKind::Or(lhs, rhs) => {
            walk_expr(lhs, f);
            walk_expr(rhs, f);
        }
        ExprKind::Call { callee, args } => {
            walk_expr(callee, f);
            for a in args {
                walk_expr(a, f);
            }
        }
        ExprKind::Member { recv, name, args, .. } => {
            walk_expr(recv, f);
            f(name, Role::Item);
            for a in args {
                walk_expr(a, f);
            }
        }
        ExprKind::Index { target, index } => {
            walk_expr(target, f);
            walk_expr(index, f);
        }
        ExprKind::With { target, fields } => {
            walk_expr(target, f);
            for (n, v) in fields {
                f(n, Role::Item);
                walk_expr(v, f);
            }
        }
        ExprKind::Is { expr, pat } => {
            walk_expr(expr, f);
            walk_pattern(pat, f);
        }
        ExprKind::If { cond, then, els } => {
            walk_expr(cond, f);
            walk_expr(then, f);
            if let Some(e) = els {
                walk_expr(e, f);
            }
        }
        ExprKind::Block(stmts, tail) => {
            for s in stmts {
                walk_stmt(s, f);
            }
            if let Some(t) = tail {
                walk_expr(t, f);
            }
        }
        ExprKind::Lambda { params, body } => {
            walk_params(params, f);
            walk_body(body, f);
        }
        ExprKind::For { var, iter, body } => {
            walk_expr(iter, f);
            f(var, Role::Binder);
            walk_expr(body, f);
        }
        ExprKind::While { cond, body } => {
            walk_expr(cond, f);
            walk_expr(body, f);
        }
        ExprKind::Return(value) => {
            if let Some(v) = value {
                walk_expr(v, f);
            }
        }
    }
}
