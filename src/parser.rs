//! 再帰下降 + 優先順位上昇法のパーサー。
//!
//! Rust と同じく、`if` / `while` / `for` の条件の位置ではレコードリテラル
//! （`Piyo { ... }`）を読まない。`if done { ... }` の `{` をブロックと
//! 取り違えないため。

use crate::ast::*;
use crate::diag::{Code, Diagnostic};
use crate::lexer::{Tok, Token};
use crate::macros::{self, Binding, Bindings, Frag, MacroDef, MacroTable, Matcher, RepOp, Rule};
use std::collections::HashMap;
use std::rc::Rc;

pub struct Parser {
    /// まだ読んでいないトークンを逆順に持つ（末尾が今の位置）。マクロの展開は今の位置で
    /// トークンを置き換えるので、逆順なら置き換えが書き出しの長さぶんで済む
    rest: Vec<Token>,
    /// 今の位置（読み始めからの通し番号。展開のたびにずれる）
    pos: usize,
    /// 読み終えたトークン（試し読みのときだけ。展開済みの断片として捕まえる）
    consumed: Option<Vec<Token>>,
    macros: Rc<MacroTable>,
    /// マクロの展開で増えたトークンの数（元の列での位置を求めるのに使う）
    delta: isize,
    /// 展開した場所（位置, 書き出したトークンの数）
    splices: Vec<(usize, usize)>,
    /// 断片（`$x:expr` など）を読めなかったときのエラー。どの規則にも当てはまらないときに見せる
    frag_err: Option<Diagnostic>,
    /// 試し読み（断片の長さを測る）中か。試し読みで定義したマクロは `local` にだけ入れる
    trial: bool,
    /// 試し読みで定義したマクロ。採用されなかった規則の中の定義を本物の表に残さない
    local: HashMap<String, Rc<MacroDef>>,
    /// 展開中の書き出しの終わりの位置（入れ子の深さを数える）
    nest: Vec<usize>,
    /// 試し読みを始めた時点での入れ子の深さ
    base_depth: usize,
    /// 一回の展開の中で測った断片（規則を変えても同じ場所は測り直さない）
    frag_cache: HashMap<(usize, u8, bool), Option<Measured>>,
    /// `{ }` の入れ子の深さ。`import` / `export` は 0（ファイルの一番外側）でだけ書ける
    nested: usize,
}

type PResult<T> = Result<T, Diagnostic>;

/// 知っている注釈。打ち間違い（`@uncheked`）を黙って読み飛ばさないよう、これ以外はエラーにする
const KNOWN_DECORATORS: &[&str] = &["alibi", "unchecked"];

/// 測った断片：元の列で何トークンぶんだったかと、展開を終えたトークン
type Measured = (usize, Vec<Token>);

pub fn parse_program(toks: Vec<Token>) -> PResult<Vec<Stmt>> {
    parse_program_with(toks, MacroTable::new())
}

/// 定義済みのマクロを使って読む
pub fn parse_program_with(toks: Vec<Token>, macros: Rc<MacroTable>) -> PResult<Vec<Stmt>> {
    let (mut stmts, tail) = parse_repl_with(toks, macros)?;
    if let Some(e) = tail {
        stmts.push(Stmt::Expr(*e));
    }
    Ok(stmts)
}

/// REPL 用：最後の式の値も返したいので、末尾の式を分けて返す
pub fn parse_repl(toks: Vec<Token>) -> PResult<(Vec<Stmt>, Option<Box<Expr>>)> {
    parse_repl_with(toks, MacroTable::new())
}

pub fn parse_repl_with(toks: Vec<Token>, macros: Rc<MacroTable>) -> PResult<(Vec<Stmt>, Option<Box<Expr>>)> {
    macros.expansions.set(0);
    let mut p = Parser::new(toks, macros);
    let (mut stmts, tail) = p.block_body(true)?;
    // 衛生：印付きの名前を整理する。末尾の式も一緒に見るので、いったん文に入れる
    let has_tail = tail.is_some();
    if let Some(e) = tail {
        stmts.push(Stmt::Expr(*e));
    }
    macros::hygiene(&mut stmts);
    let tail = if has_tail {
        match stmts.pop() {
            Some(Stmt::Expr(e)) => Some(Box::new(e)),
            _ => unreachable!(),
        }
    } else {
        None
    };
    Ok((stmts, tail))
}

fn ends_with_block(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::If { .. } | ExprKind::Block(..) | ExprKind::For { .. } | ExprKind::While { .. }
    )
}

/// 型の小文字の別名（`string` / `integer` / `boolean` / `float` の4つだけ）を正式名に直す。
/// 型の位置では読んだ時点で正式名にするので、エラー表示や静的検査には正式名しか出ない。
pub fn canonical_type_name(name: String) -> String {
    match macros::strip(&name) {
        "string" => "String".into(),
        "integer" => "Integer".into(),
        "boolean" => "Boolean".into(),
        "float" => "Float".into(),
        _ => name,
    }
}

/// 型の定義に使えない名前：別名のある組み込みの型の正式名と、その小文字の別名。
/// 変数名には使える（型の位置では常に組み込みの型として読む）。
pub fn is_reserved_type_name(name: &str) -> bool {
    matches!(
        name,
        "String" | "Integer" | "Boolean" | "Float" | "string" | "integer" | "boolean" | "float"
    )
}

fn capitalized(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_uppercase())
}

impl Parser {
    fn new(toks: Vec<Token>, macros: Rc<MacroTable>) -> Parser {
        let mut rest = toks;
        rest.reverse();
        Parser {
            rest,
            pos: 0,
            consumed: None,
            macros,
            delta: 0,
            splices: Vec::new(),
            frag_err: None,
            trial: false,
            local: HashMap::new(),
            nest: Vec::new(),
            base_depth: 0,
            frag_cache: HashMap::new(),
            nested: 0,
        }
    }

    /// 通し番号 j のトークン（j は今の位置より後ろ。Eof より先は Eof）
    fn at(&self, j: usize) -> &Token {
        let k = (j - self.pos).min(self.rest.len() - 1);
        &self.rest[self.rest.len() - 1 - k]
    }
    /// Eof の通し番号
    fn eof_index(&self) -> usize {
        self.pos + self.rest.len() - 1
    }
    /// 通し番号 a..b のトークンのコピー
    fn range(&self, a: usize, b: usize) -> Vec<Token> {
        (a..b).map(|j| self.at(j).clone()).collect()
    }
    fn peek(&self) -> &Tok {
        &self.at(self.pos).tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.at(self.pos + n).tok
    }
    fn cur(&self) -> &Token {
        self.at(self.pos)
    }
    fn advance(&mut self) -> Token {
        if self.rest.len() > 1 {
            let t = self.rest.pop().unwrap();
            self.pos += 1;
            if let Some(c) = &mut self.consumed {
                c.push(t.clone());
            }
            t
        } else {
            self.rest[0].clone()
        }
    }
    fn skip_to(&mut self, j: usize) {
        while self.pos < j && self.rest.len() > 1 {
            self.advance();
        }
    }
    fn check(&self, t: &Tok) -> bool {
        self.peek() == t
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.check(t) {
            self.advance();
            true
        } else {
            false
        }
    }
    fn err<T>(&self, msg: &str) -> PResult<T> {
        let t = self.cur();
        Err(Diagnostic::syntax(msg, t.line, t.col))
    }
    fn expect(&mut self, t: &Tok, what: &str) -> PResult<Token> {
        if self.check(t) {
            Ok(self.advance())
        } else {
            self.err(&format!(
                "{} が必要です（{} がありました）",
                what,
                describe(self.peek())
            ))
        }
    }
    fn ident(&mut self, what: &str) -> PResult<String> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.advance();
                Ok(s)
            }
            other => self.err(&format!("{} が必要です（{} がありました）", what, describe(&other))),
        }
    }

    // ---------------------------------------------------------------- blocks

    /// `{` の内側（またはファイル全体）を読む。
    fn block_body(&mut self, top: bool) -> PResult<(Vec<Stmt>, Option<Box<Expr>>)> {
        let mut stmts = Vec::new();
        loop {
            while self.eat(&Tok::Semi) {}
            if self.expand_macro(false)? {
                continue;
            }
            if self.at_macro_def() {
                self.macro_def()?;
                continue;
            }
            if (top && self.check(&Tok::Eof)) || (!top && self.check(&Tok::RBrace)) {
                return Ok((stmts, None));
            }
            if self.check(&Tok::Eof) {
                return self.err("`}` が必要です");
            }
            match self.statement()? {
                StmtOrTail::Stmt(s) => stmts.push(s),
                StmtOrTail::Tail(e) => {
                    let end = if top { Tok::Eof } else { Tok::RBrace };
                    if self.check(&end) {
                        return Ok((stmts, Some(Box::new(e))));
                    }
                    if ends_with_block(&e) {
                        stmts.push(Stmt::Expr(e));
                        continue;
                    }
                    return self.err(&format!("`;` が必要です（{} がありました）", describe(self.peek())));
                }
            }
        }
    }

    fn block(&mut self) -> PResult<Expr> {
        let t = self.expect(&Tok::LBrace, "`{`")?;
        self.nested += 1;
        let body = self.block_body(false);
        self.nested -= 1;
        let (stmts, tail) = body?;
        self.expect(&Tok::RBrace, "`}`")?;
        Ok(Expr {
            kind: ExprKind::Block(stmts, tail),
            line: t.line,
            col: t.col,
        })
    }

    /// 注釈を読む。`@unchecked("理由")` があれば理由を返す。
    /// ほかの注釈（profiler 向けの `@alibi` など）は今は読み飛ばす
    fn decorators(&mut self) -> PResult<Option<String>> {
        let mut unchecked = None;
        while self.check(&Tok::At) {
            let at = self.advance();
            let name = self.ident("注釈の名前")?;
            let mut reason = String::new();
            if self.check(&Tok::LParen) {
                let mut depth = 0;
                loop {
                    match self.advance().tok {
                        Tok::LParen => depth += 1,
                        Tok::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Tok::Str(s) if depth == 1 && reason.is_empty() => reason = s.to_string(),
                        Tok::Eof => return self.err("`)` が必要です"),
                        _ => {}
                    }
                }
            }
            let plain = crate::macros::strip_marks_in(&name);
            if !KNOWN_DECORATORS.contains(&plain.as_str()) {
                return Err(Diagnostic::syntax(
                    &format!(
                        "`@{}` という注釈は知りません（使えるのは {}）",
                        plain,
                        KNOWN_DECORATORS
                            .iter()
                            .map(|d| format!("`@{}`", d))
                            .collect::<Vec<_>>()
                            .join("、")
                    ),
                    at.line,
                    at.col,
                ));
            }
            if plain == "unchecked" {
                if reason.trim().is_empty() {
                    return Err(Diagnostic::syntax(
                        "`@unchecked` には理由を書いてください（`@unchecked(\"理由\")`）",
                        at.line,
                        at.col,
                    ));
                }
                unchecked = Some(reason);
            }
        }
        Ok(unchecked)
    }

    fn statement(&mut self) -> PResult<StmtOrTail> {
        let at = self.cur().clone();
        match self.decorators()? {
            None => self.statement_body(),
            Some(reason) => match self.statement_body()? {
                // import は検査を外すものではない（読み込みは一番外側の import だけを見る）
                StmtOrTail::Stmt(Stmt::Import { .. }) => Err(Diagnostic::syntax(
                    "`import` に `@unchecked` は付けられません（読み込んだ先を検査したくないときは `--unchecked`）",
                    at.line,
                    at.col,
                )),
                StmtOrTail::Stmt(s) => Ok(StmtOrTail::Stmt(Stmt::Unchecked {
                    reason,
                    stmt: Box::new(s),
                })),
                // `@unchecked("…") { ... }` のようにブロックで終わる式は、後ろに文が続くなら文として扱う
                StmtOrTail::Tail(e) if ends_with_block(&e) && !self.check(&Tok::RBrace) && !self.check(&Tok::Eof) => {
                    Ok(StmtOrTail::Stmt(Stmt::Unchecked {
                        reason,
                        stmt: Box::new(Stmt::Expr(e)),
                    }))
                }
                StmtOrTail::Tail(_) => Err(Diagnostic::syntax(
                    "`@unchecked` は文の前に書いてください（ブロックの最後の式には付けられません。`;` を付けるか `let` で受けてください）",
                    at.line,
                    at.col,
                )),
            },
        }
    }

    fn statement_body(&mut self) -> PResult<StmtOrTail> {
        let t = self.cur().clone();
        match t.tok {
            Tok::Let | Tok::LetBang => {
                self.advance();
                let mutable = t.tok == Tok::LetBang;
                let name = self.ident("変数名")?;
                let ty = if self.eat(&Tok::Colon) {
                    Some(self.type_expr()?)
                } else {
                    None
                };
                self.expect(&Tok::Assign, "`=`")?;
                let value = self.expr()?;
                self.expect_semi()?;
                Ok(StmtOrTail::Stmt(Stmt::Let {
                    name,
                    mutable,
                    ty,
                    value,
                    line: t.line,
                    col: t.col,
                }))
            }
            Tok::Function if matches!(self.peek_at(1), Tok::Ident(_)) => {
                self.advance();
                let name = self.ident("関数名")?;
                let params = self.params()?;
                let ret = self.ret_type()?;
                let body = Rc::new(self.block()?);
                Ok(StmtOrTail::Stmt(Stmt::Function {
                    name,
                    params,
                    ret,
                    body,
                    line: t.line,
                }))
            }
            Tok::Generic => {
                self.advance();
                let name = self.ident("総称関数の名前")?;
                let params = self.params()?.into_iter().map(|p| p.name).collect();
                let pure = matches!(self.peek(), Tok::Ident(s) if s == "pure");
                if pure {
                    self.advance();
                }
                self.expect_semi()?;
                Ok(StmtOrTail::Stmt(Stmt::Generic {
                    name,
                    params,
                    pure,
                    line: t.line,
                }))
            }
            Tok::Method => {
                self.advance();
                let name = self.ident("メソッド名")?;
                let qualifier = if self.eat(&Tok::Colon) {
                    match self.ident("`before` / `after` / `around`")?.as_str() {
                        "before" => Qualifier::Before,
                        "after" => Qualifier::After,
                        "around" => Qualifier::Around,
                        other => return self.err(&format!("知らない修飾子です: `:{}`", other)),
                    }
                } else {
                    Qualifier::Primary
                };
                let params = self.params()?;
                let ret = self.ret_type()?;
                let body = Rc::new(self.block()?);
                Ok(StmtOrTail::Stmt(Stmt::Method {
                    name,
                    qualifier,
                    params,
                    ret,
                    body,
                    doc: None,
                    line: t.line,
                }))
            }
            Tok::Record => {
                self.advance();
                if let Tok::Ident(n) = self.peek()
                    && is_reserved_type_name(macros::strip(n))
                {
                    let plain = macros::strip(n);
                    return self.err(&format!(
                        "`{}` は組み込みの型の名前なので、レコード名には使えません（正式名 String / Integer / Boolean / Float と小文字の別名 string / integer / boolean / float は予約されています）",
                        plain
                    ));
                }
                let name = self.ident("レコード名")?;
                let parent = if self.eat(&Tok::Colon) {
                    Some(self.ident("親のレコード名")?)
                } else {
                    None
                };
                self.expect(&Tok::LBrace, "`{`")?;
                let mut fields = Vec::new();
                while !self.check(&Tok::RBrace) {
                    // `?wings: Integer`：省略できるフィールド（省略すると void、型は `Integer | void`）
                    let optional = self.eat(&Tok::Question);
                    let fname = self.ident("フィールド名")?;
                    let ty = if self.eat(&Tok::Colon) {
                        self.type_expr()?
                    } else {
                        TypeExpr::Any
                    };
                    fields.push(Param {
                        name: fname,
                        ty,
                        optional,
                    });
                    if !self.eat(&Tok::Comma) && !self.eat(&Tok::Semi) {
                        break;
                    }
                }
                self.expect(&Tok::RBrace, "`}`")?;
                self.eat(&Tok::Semi);
                Ok(StmtOrTail::Stmt(Stmt::Record {
                    name,
                    parent,
                    fields,
                    line: t.line,
                }))
            }
            Tok::Import => {
                if self.nested > 0 {
                    return Err(Diagnostic::syntax(
                        "`import` はファイルの一番外側に書いてください",
                        t.line,
                        t.col,
                    ));
                }
                self.advance();
                let module = match self.peek().clone() {
                    Tok::Str(path) => {
                        self.advance();
                        if path.trim().is_empty() {
                            return Err(Diagnostic::syntax("import するファイルの名前が空です", t.line, t.col));
                        }
                        ModRef::File(path.to_string())
                    }
                    _ => {
                        // `conspire.base` のように `.` でつないだ名前
                        let mut name = macros::strip(&self.ident("モジュール名")?).to_string();
                        while self.eat(&Tok::Dot) {
                            name.push('.');
                            name.push_str(macros::strip(&self.ident("モジュール名")?));
                        }
                        ModRef::Std(name)
                    }
                };
                let names = if self.eat(&Tok::LBrace) {
                    let mut names = Vec::new();
                    while !self.check(&Tok::RBrace) {
                        let at = self.cur().clone();
                        let n = self.ident("import する名前")?;
                        names.push((n, at.line, at.col));
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(&Tok::RBrace, "`}`")?;
                    Some(names)
                } else {
                    None
                };
                self.expect_semi()?;
                if matches!(&module, ModRef::Std(n) if n == "corpse") {
                    self.load_corpse()?;
                }
                Ok(StmtOrTail::Stmt(Stmt::Import {
                    module,
                    names,
                    line: t.line,
                    col: t.col,
                }))
            }
            Tok::Export => {
                if self.nested > 0 {
                    return Err(Diagnostic::syntax(
                        "`export` はファイルの一番外側に書いてください",
                        t.line,
                        t.col,
                    ));
                }
                self.advance();
                // `export class ...` のように、後ろがマクロならまず展開する
                while self.expand_macro(false)? {}
                let stmt = match self.statement()? {
                    StmtOrTail::Stmt(s) => s,
                    StmtOrTail::Tail(_) => {
                        return Err(Diagnostic::syntax(
                            "`export` の後ろには定義（let / function / generic / method / record）を書いてください",
                            t.line,
                            t.col,
                        ));
                    }
                };
                let mut inner = &stmt;
                while let Stmt::Unchecked { stmt, .. } = inner {
                    inner = stmt;
                }
                match inner {
                    Stmt::Let { mutable: true, .. } => {
                        return Err(Diagnostic::syntax(
                            "`let!` の変数は export できません（公開できるのは `let` / `const` だけ）",
                            t.line,
                            t.col,
                        ));
                    }
                    Stmt::Let { .. }
                    | Stmt::Function { .. }
                    | Stmt::Generic { .. }
                    | Stmt::Method { .. }
                    | Stmt::Record { .. } => {}
                    _ => {
                        return Err(Diagnostic::syntax(
                            "`export` の後ろには定義（let / function / generic / method / record）を書いてください",
                            t.line,
                            t.col,
                        ));
                    }
                }
                Ok(StmtOrTail::Stmt(Stmt::Export {
                    stmt: Box::new(stmt),
                    line: t.line,
                    col: t.col,
                }))
            }
            _ => {
                let e = self.expr()?;
                if self.check(&Tok::Assign) {
                    let at = self.advance();
                    let value = self.expr()?;
                    self.expect_semi()?;
                    return match e.kind {
                        ExprKind::Ident(name) => Ok(StmtOrTail::Stmt(Stmt::Assign {
                            name,
                            value,
                            line: at.line,
                            col: e.col,
                        })),
                        ExprKind::Member {
                            recv,
                            name,
                            call: false,
                            ..
                        } => {
                            let col = recv.col;
                            Ok(StmtOrTail::Stmt(Stmt::SetMember {
                                recv: *recv,
                                name,
                                value,
                                line: at.line,
                                col,
                            }))
                        }
                        _ => Err(Diagnostic::syntax("ここには代入できません", at.line, at.col)),
                    };
                }
                if self.eat(&Tok::Semi) {
                    Ok(StmtOrTail::Stmt(Stmt::Expr(e)))
                } else {
                    Ok(StmtOrTail::Tail(e))
                }
            }
        }
    }

    fn expect_semi(&mut self) -> PResult<()> {
        if self.eat(&Tok::Semi) || self.check(&Tok::RBrace) || self.check(&Tok::Eof) {
            Ok(())
        } else {
            self.err(&format!("`;` が必要です（{} がありました）", describe(self.peek())))
        }
    }

    fn params(&mut self) -> PResult<Vec<Param>> {
        self.expect(&Tok::LParen, "`(`")?;
        let mut out = Vec::new();
        while !self.check(&Tok::RParen) {
            let name = match self.peek().clone() {
                Tok::Ident(s) => {
                    self.advance();
                    s
                }
                _ => return self.err("引数名が必要です"),
            };
            let ty = if self.eat(&Tok::Colon) {
                self.type_expr()?
            } else {
                TypeExpr::Any
            };
            out.push(Param {
                name,
                ty,
                optional: false,
            });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen, "`)`")?;
        Ok(out)
    }

    /// 引数の後ろの戻り値の型注釈（`): String`）。なければ None
    fn ret_type(&mut self) -> PResult<Option<TypeExpr>> {
        if self.eat(&Tok::Colon) {
            Ok(Some(self.type_expr()?))
        } else {
            Ok(None)
        }
    }

    // ----------------------------------------------------------------- types

    fn type_expr(&mut self) -> PResult<TypeExpr> {
        let first = self.type_atom()?;
        if !self.check(&Tok::Pipe) {
            return Ok(first);
        }
        let mut alts = vec![first];
        while self.eat(&Tok::Pipe) {
            alts.push(self.type_atom()?);
        }
        Ok(TypeExpr::Union(alts))
    }

    fn type_atom(&mut self) -> PResult<TypeExpr> {
        if self.eat(&Tok::Void) {
            return Ok(TypeExpr::Void);
        }
        let name = canonical_type_name(self.ident("型の名前")?);
        if name == "_" {
            return Ok(TypeExpr::Any);
        }
        if self.eat(&Tok::LBracket) {
            let mut args = Vec::new();
            while !self.check(&Tok::RBracket) {
                args.push(self.type_expr()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(&Tok::RBracket, "`]`")?;
            return Ok(TypeExpr::Apply(name, args));
        }
        Ok(TypeExpr::Named(name))
    }

    // -------------------------------------------------------------- patterns

    /// `is` の直後。素の名前は型として読む（`is String s`、`is Piyo`）。
    fn pattern_top(&mut self) -> PResult<Pattern> {
        match self.peek().clone() {
            Tok::Ident(name) if name != "_" => {
                let ty = self.type_atom()?;
                let _ = name;
                self.type_pattern_rest(ty)
            }
            _ => self.pattern(),
        }
    }

    fn type_pattern_rest(&mut self, ty: TypeExpr) -> PResult<Pattern> {
        let bind = match self.peek().clone() {
            Tok::Ident(s) => {
                self.advance();
                Some(s)
            }
            _ => None,
        };
        let fields = if bind.is_none() && self.check(&Tok::LBrace) && self.looks_like_field_pattern() {
            self.advance();
            let mut fs = Vec::new();
            while !self.check(&Tok::RBrace) {
                let f = self.ident("フィールド名")?;
                let p = if self.eat(&Tok::Colon) {
                    self.pattern()?
                } else {
                    Pattern::Bind(f.clone())
                };
                fs.push((f, p));
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(&Tok::RBrace, "`}`")?;
            Some(fs)
        } else {
            None
        };
        Ok(Pattern::Type { ty, bind, fields })
    }

    /// `if x is Piyo { name } { ... }` と `if x is Piyo { ... }` を見分ける。
    /// `{` の後が `名前 ,` / `名前 :` / `名前 }` なら分解パターン。
    fn looks_like_field_pattern(&self) -> bool {
        if *self.peek_at(1) == Tok::RBrace {
            // `is Piyo {}` は空の分解ではなく空のブロックとみなす
            return false;
        }
        matches!(self.peek_at(1), Tok::Ident(_)) && matches!(self.peek_at(2), Tok::Comma | Tok::Colon)
            || (matches!(self.peek_at(1), Tok::Ident(_))
                && *self.peek_at(2) == Tok::RBrace
                && *self.peek_at(3) == Tok::LBrace)
    }

    fn pattern(&mut self) -> PResult<Pattern> {
        let t = self.cur().clone();
        match t.tok.clone() {
            Tok::Void => {
                self.advance();
                Ok(Pattern::Void)
            }
            Tok::Ident(s) if s == "_" => {
                self.advance();
                Ok(Pattern::Wildcard)
            }
            Tok::Ident(s) if capitalized(&s) => {
                let ty = self.type_atom()?;
                self.type_pattern_rest(ty)
            }
            Tok::Ident(s) => {
                self.advance();
                Ok(Pattern::Bind(s))
            }
            Tok::LBracket => {
                self.advance();
                let mut items = Vec::new();
                let mut rest = None;
                while !self.check(&Tok::RBracket) {
                    if self.eat(&Tok::Ellipsis) {
                        rest = Some(self.ident("残りを受ける名前")?);
                        break;
                    }
                    items.push(self.pattern()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RBracket, "`]`")?;
                Ok(Pattern::List { items, rest })
            }
            Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::True | Tok::False | Tok::Minus => {
                let e = self.unary(false)?;
                Ok(Pattern::Literal(Box::new(e)))
            }
            other => self.err(&format!("パターンが必要です（{} がありました）", describe(&other))),
        }
    }

    // ----------------------------------------------------------- expressions

    pub fn expr(&mut self) -> PResult<Expr> {
        self.expr_with(true)
    }

    fn expr_with(&mut self, allow_rec: bool) -> PResult<Expr> {
        let e = self.or_expr(allow_rec)?;
        // `c ?a : b`（`?` の直後に名前）も三項演算子の打ち間違い
        if self.check(&Tok::Question) {
            let t = self.at(self.pos).clone();
            return Err(Diagnostic::new(Code::Ternary, t.line, t.col, 1));
        }
        Ok(e)
    }

    fn or_expr(&mut self, r: bool) -> PResult<Expr> {
        let mut lhs = self.and_expr(r)?;
        while self.check(&Tok::OrOr) {
            let t = self.advance();
            let rhs = self.and_expr(r)?;
            lhs = Expr {
                kind: ExprKind::Or(Box::new(lhs), Box::new(rhs)),
                line: t.line,
                col: t.col,
            };
        }
        Ok(lhs)
    }

    fn and_expr(&mut self, r: bool) -> PResult<Expr> {
        let mut lhs = self.cmp_expr(r)?;
        while self.check(&Tok::AndAnd) {
            let t = self.advance();
            let rhs = self.cmp_expr(r)?;
            lhs = Expr {
                kind: ExprKind::And(Box::new(lhs), Box::new(rhs)),
                line: t.line,
                col: t.col,
            };
        }
        Ok(lhs)
    }

    fn cmp_expr(&mut self, r: bool) -> PResult<Expr> {
        let lhs = self.with_expr(r)?;
        let op = match self.peek() {
            Tok::Lt => BinOp::Lt,
            Tok::Gt => BinOp::Gt,
            Tok::Le => BinOp::Le,
            Tok::Ge => BinOp::Ge,
            Tok::Is => {
                let t = self.advance();
                let pat = self.pattern_top()?;
                return Ok(Expr {
                    kind: ExprKind::Is {
                        expr: Box::new(lhs),
                        pat,
                    },
                    line: t.line,
                    col: t.col,
                });
            }
            _ => return Ok(lhs),
        };
        let t = self.advance();
        let rhs = self.with_expr(r)?;
        if matches!(self.peek(), Tok::Lt | Tok::Gt | Tok::Le | Tok::Ge) {
            return self.err("比較はつなげられません。`&&` で分けてください");
        }
        Ok(Expr {
            kind: ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            line: t.line,
            col: t.col,
        })
    }

    fn with_expr(&mut self, r: bool) -> PResult<Expr> {
        let mut e = self.add_expr(r)?;
        while self.check(&Tok::With) {
            let t = self.advance();
            self.expect(&Tok::LBrace, "`{`")?;
            let fields = self.field_inits()?;
            e = Expr {
                kind: ExprKind::With {
                    target: Box::new(e),
                    fields,
                },
                line: t.line,
                col: t.col,
            };
        }
        Ok(e)
    }

    fn add_expr(&mut self, r: bool) -> PResult<Expr> {
        let mut lhs = self.mul_expr(r)?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => return Ok(lhs),
            };
            let t = self.advance();
            let rhs = self.mul_expr(r)?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                line: t.line,
                col: t.col,
            };
        }
    }

    fn mul_expr(&mut self, r: bool) -> PResult<Expr> {
        let mut lhs = self.unary(r)?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => return Ok(lhs),
            };
            let t = self.advance();
            let rhs = self.unary(r)?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                line: t.line,
                col: t.col,
            };
        }
    }

    fn unary(&mut self, r: bool) -> PResult<Expr> {
        let t = self.cur().clone();
        let op = match t.tok {
            Tok::Minus => UnOp::Neg,
            Tok::Bang => UnOp::Not,
            _ => return self.postfix(r),
        };
        self.advance();
        let e = self.unary(r)?;
        Ok(Expr {
            kind: ExprKind::Unary { op, expr: Box::new(e) },
            line: t.line,
            col: t.col,
        })
    }

    fn args(&mut self) -> PResult<Vec<Expr>> {
        let mut args = Vec::new();
        while !self.check(&Tok::RParen) {
            args.push(self.expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen, "`)`")?;
        Ok(args)
    }

    fn postfix(&mut self, r: bool) -> PResult<Expr> {
        let mut e = self.primary(r)?;
        loop {
            let t = self.cur().clone();
            match t.tok {
                Tok::LParen => {
                    self.advance();
                    let args = self.args()?;
                    e = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(e),
                            args,
                        },
                        line: t.line,
                        col: t.col,
                    };
                }
                Tok::Dot => {
                    self.advance();
                    let name = self.ident("`.` の後の名前")?;
                    let (args, call) = if self.check(&Tok::LParen) {
                        self.advance();
                        (self.args()?, true)
                    } else {
                        (vec![], false)
                    };
                    e = Expr {
                        kind: ExprKind::Member {
                            recv: Box::new(e),
                            name,
                            args,
                            call,
                        },
                        line: t.line,
                        col: t.col,
                    };
                }
                Tok::LBracket => {
                    self.advance();
                    let index = self.expr()?;
                    self.expect(&Tok::RBracket, "`]`")?;
                    e = Expr {
                        kind: ExprKind::Index {
                            target: Box::new(e),
                            index: Box::new(index),
                        },
                        line: t.line,
                        col: t.col,
                    };
                }
                _ => return Ok(e),
            }
        }
    }

    fn field_inits(&mut self) -> PResult<Vec<(String, Expr)>> {
        // `{` は読み済み
        let mut fields: Vec<(String, Expr)> = Vec::new();
        while !self.check(&Tok::RBrace) {
            let t = self.cur().clone();
            let name = self.ident("フィールド名")?;
            let plain = macros::strip(&name);
            if fields.iter().any(|(prev, _)| macros::strip(prev) == plain) {
                return Err(Diagnostic::syntax(
                    &format!("フィールド `{}` が重複しています", plain),
                    t.line,
                    t.col,
                ));
            }
            let value = if self.eat(&Tok::Colon) {
                self.expr()?
            } else {
                Expr {
                    kind: ExprKind::Ident(name.clone()),
                    line: t.line,
                    col: t.col,
                }
            };
            fields.push((name, value));
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RBrace, "`}`")?;
        Ok(fields)
    }

    /// `(` から対応する `)` の次が `=>` かどうか
    fn is_arrow_ahead(&self) -> bool {
        let mut depth = 0;
        let mut i = self.pos;
        while i <= self.eof_index() {
            match self.at(i).tok {
                Tok::LParen => depth += 1,
                Tok::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return self.at(i + 1).tok == Tok::Arrow;
                    }
                }
                Tok::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn lambda_body(&mut self) -> PResult<Rc<Expr>> {
        Ok(Rc::new(if self.check(&Tok::LBrace) {
            self.block()?
        } else {
            self.expr()?
        }))
    }

    fn primary(&mut self, allow_rec: bool) -> PResult<Expr> {
        while self.expand_macro(true)? {}
        let t = self.cur().clone();
        let mk = |kind| {
            Ok(Expr {
                kind,
                line: t.line,
                col: t.col,
            })
        };
        match t.tok.clone() {
            Tok::Question => Err(Diagnostic::new(Code::Ternary, t.line, t.col, 1)),
            Tok::Int(n) => {
                self.advance();
                mk(ExprKind::Int(n))
            }
            Tok::Float(f) => {
                self.advance();
                mk(ExprKind::Float(f))
            }
            Tok::Str(s) => {
                self.advance();
                mk(ExprKind::Str(s.into()))
            }
            Tok::True => {
                self.advance();
                mk(ExprKind::Bool(true))
            }
            Tok::False => {
                self.advance();
                mk(ExprKind::Bool(false))
            }
            Tok::Void => {
                self.advance();
                mk(ExprKind::Void)
            }
            Tok::Ident(name) => {
                // `x => ...`
                if *self.peek_at(1) == Tok::Arrow {
                    self.advance();
                    self.advance();
                    let body = self.lambda_body()?;
                    return mk(ExprKind::Lambda {
                        params: vec![Param {
                            name,
                            ty: TypeExpr::Any,
                            optional: false,
                        }],
                        body,
                    });
                }
                // `new Piyo()` は知らない子
                if macros::strip(&name) == "new"
                    && let Tok::Ident(ty) = self.peek_at(1).clone()
                {
                    return Err(Diagnostic::new(Code::NewOperator, t.line, t.col, 3).arg(&ty));
                }
                self.advance();
                if allow_rec && capitalized(&name) && self.check(&Tok::LBrace) {
                    self.advance();
                    let fields = self.field_inits()?;
                    return mk(ExprKind::RecordLit { name, fields });
                }
                mk(ExprKind::Ident(name))
            }
            Tok::LParen => {
                if self.is_arrow_ahead() {
                    let params = self.params()?;
                    self.expect(&Tok::Arrow, "`=>`")?;
                    let body = self.lambda_body()?;
                    return mk(ExprKind::Lambda { params, body });
                }
                self.advance();
                let e = self.expr()?;
                self.expect(&Tok::RParen, "`)`")?;
                Ok(e)
            }
            Tok::LBracket => {
                self.advance();
                let mut items = Vec::new();
                while !self.check(&Tok::RBracket) {
                    items.push(self.expr()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RBracket, "`]`")?;
                mk(ExprKind::List(items))
            }
            Tok::LBrace => self.block(),
            Tok::Function => {
                self.advance();
                let params = self.params()?;
                let body = Rc::new(self.block()?);
                mk(ExprKind::Lambda { params, body })
            }
            Tok::If => {
                self.advance();
                let cond = self.expr_with(false)?;
                let then = self.block()?;
                let els = if self.eat(&Tok::Else) {
                    if self.check(&Tok::If) {
                        Some(Box::new(self.primary(true)?))
                    } else {
                        Some(Box::new(self.block()?))
                    }
                } else {
                    None
                };
                mk(ExprKind::If {
                    cond: Box::new(cond),
                    then: Box::new(then),
                    els,
                })
            }
            Tok::Return => {
                // `return;` / `return 式;`。一番内側の function / method / ラムダから抜ける
                self.advance();
                let value = if matches!(
                    self.peek(),
                    Tok::Semi | Tok::RBrace | Tok::RParen | Tok::RBracket | Tok::Comma | Tok::Eof
                ) {
                    None
                } else {
                    Some(Box::new(self.expr()?))
                };
                mk(ExprKind::Return(value))
            }
            Tok::While => {
                self.advance();
                let cond = self.expr_with(false)?;
                let body = self.block()?;
                mk(ExprKind::While {
                    cond: Box::new(cond),
                    body: Box::new(body),
                })
            }
            Tok::For => {
                self.advance();
                let var = self.ident("ループ変数")?;
                self.expect(&Tok::In, "`in`")?;
                let iter = self.expr_with(false)?;
                let body = self.block()?;
                mk(ExprKind::For {
                    var,
                    iter: Box::new(iter),
                    body: Box::new(body),
                })
            }
            other => self.err(&format!("式が必要です（{} がありました）", describe(&other))),
        }
    }
}

enum StmtOrTail {
    Stmt(Stmt),
    Tail(Expr),
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{}`", s),
        Tok::Int(n) => format!("`{}`", n),
        Tok::Float(f) => format!("`{}`", f),
        Tok::Str(_) => "文字列".into(),
        Tok::Eof => "ファイルの終わり".into(),
        other => format!("`{}`", tok_text(other)),
    }
}

fn tok_text(t: &Tok) -> &'static str {
    match t {
        Tok::Let => "let",
        Tok::LetBang => "let!",
        Tok::Function => "function",
        Tok::Method => "method",
        Tok::Generic => "generic",
        Tok::Record => "record",
        Tok::If => "if",
        Tok::Else => "else",
        Tok::Is => "is",
        Tok::For => "for",
        Tok::In => "in",
        Tok::While => "while",
        Tok::True => "true",
        Tok::False => "false",
        Tok::Void => "void",
        Tok::With => "with",
        Tok::Import => "import",
        Tok::Export => "export",
        Tok::Return => "return",
        Tok::LParen => "(",
        Tok::RParen => ")",
        Tok::LBrace => "{",
        Tok::RBrace => "}",
        Tok::LBracket => "[",
        Tok::RBracket => "]",
        Tok::Comma => ",",
        Tok::Semi => ";",
        Tok::Colon => ":",
        Tok::Dot => ".",
        Tok::Ellipsis => "...",
        Tok::Plus => "+",
        Tok::Minus => "-",
        Tok::Star => "*",
        Tok::Slash => "/",
        Tok::Percent => "%",
        Tok::Lt => "<",
        Tok::Gt => ">",
        Tok::Le => "<=",
        Tok::Ge => ">=",
        Tok::Assign => "=",
        Tok::Arrow => "=>",
        Tok::AndAnd => "&&",
        Tok::OrOr => "||",
        Tok::Bang => "!",
        Tok::Pipe => "|",
        Tok::At => "@",
        _ => "?",
    }
}

// ------------------------------------------------------------------ macros

/// 断片の試し読みで、元の列から一度にコピーするトークンの数の初め
const MEASURE_WINDOW: usize = 256;

impl Parser {
    fn lookup_macro(&self, name: &str) -> Option<Rc<MacroDef>> {
        self.local
            .get(macros::strip(name))
            .cloned()
            .or_else(|| self.macros.get(name))
    }

    fn define_macro(&mut self, def: MacroDef) {
        if self.trial {
            self.local.insert(def.name.clone(), Rc::new(def));
        } else {
            self.macros.define(def);
        }
    }

    /// 通し番号 start の開き括弧に対応する閉じ括弧（limit まで探す）
    fn close_from(&self, start: usize, limit: usize) -> Option<usize> {
        let mut depth = 0usize;
        for j in start..=limit.min(self.eof_index()) {
            let t = &self.at(j).tok;
            if macros::is_open(t) {
                depth += 1;
            } else if macros::is_close(t) {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            } else if *t == Tok::Eof {
                return None;
            }
        }
        None
    }

    fn at_macro_def(&self) -> bool {
        matches!(self.peek(), Tok::Ident(s) if macros::strip(s) == "macro")
            && matches!(self.peek_at(1), Tok::Ident(_))
            && *self.peek_at(2) == Tok::LBrace
    }

    /// `macro name { (パターン) => { テンプレート } ... }`
    fn macro_def(&mut self) -> PResult<()> {
        let t = self.advance();
        let name = macros::strip(&self.ident("マクロの名前")?).to_string();
        self.expect(&Tok::LBrace, "`{`")?;
        let mut rules = Vec::new();
        loop {
            while self.eat(&Tok::Semi) || self.eat(&Tok::Comma) {}
            if self.eat(&Tok::RBrace) {
                break;
            }
            // パターンの外側の括弧は区切りにすぎない。`swap(a, b)` を受けるなら `{ ($a:ident, $b:ident) }`
            if !macros::is_open(self.peek()) {
                return self.err("マクロの規則は `( パターン ) => { テンプレート }` と書きます");
            }
            let close = self.close_of_here()?;
            let matcher = macros::parse_matcher(&self.range(self.pos + 1, close))?;
            self.skip_to(close + 1);
            self.expect(&Tok::Arrow, "`=>`")?;
            if !macros::is_open(self.peek()) {
                return self.err("テンプレートは `{ ... }` で囲んでください");
            }
            let close = self.close_of_here()?;
            let template = macros::parse_template(&self.range(self.pos + 1, close))?;
            self.skip_to(close + 1);
            let rule = Rule { matcher, template };
            macros::check_rule(&rule).map_err(|mut d| {
                if d.line == 0 {
                    d.line = t.line;
                    d.col = t.col;
                }
                d
            })?;
            rules.push(rule);
        }
        if rules.is_empty() {
            return Err(Diagnostic::syntax(
                &format!("マクロ `{}` に規則がありません", name),
                t.line,
                t.col,
            ));
        }
        self.define_macro(MacroDef {
            name,
            rules,
            line: t.line,
        });
        Ok(())
    }

    fn close_of_here(&self) -> PResult<usize> {
        match self.close_from(self.pos, usize::MAX) {
            Some(c) => Ok(c),
            None => self.err("括弧が閉じられていません"),
        }
    }

    /// `import corpse;`：corpse のマクロ（`class`）を読み込む
    fn load_corpse(&mut self) -> PResult<()> {
        if self.macros.corpse_loaded.get() || (self.trial && self.local.contains_key("class")) {
            return Ok(());
        }
        let toks = crate::lexer::tokenize(macros::CORPSE_SRC)?;
        let mut p = Parser::new(toks, self.macros.clone());
        p.trial = self.trial;
        let (stmts, tail) = p.block_body(true)?;
        debug_assert!(stmts.is_empty() && tail.is_none(), "corpse はマクロだけを定義する");
        if self.trial {
            self.local.extend(p.local);
        } else {
            self.macros.corpse_loaded.set(true);
        }
        Ok(())
    }

    /// 今の位置で展開中の書き出しの入れ子の深さ
    fn depth_at(&self, pos: usize) -> usize {
        self.base_depth + self.nest.iter().filter(|&&e| e > pos).count()
    }

    /// 今の位置がマクロの呼び出しなら一回だけ展開して true を返す。
    ///
    /// 式の位置（`in_expr`）では書き出しを `( )` で包み、`twice(1 + 2) * 2` の `* 2` が
    /// 中に食い込まないようにする。文の頭では、後ろに演算子などが続いて式として使われて
    /// いるときだけ包む（`class` のように文を書き出すマクロは包めない）
    fn expand_macro(&mut self, in_expr: bool) -> PResult<bool> {
        let t = self.cur().clone();
        let Tok::Ident(name) = &t.tok else {
            return Ok(false);
        };
        let Some(def) = self.lookup_macro(name) else {
            if macros::strip(name) == "class" {
                return Err(Diagnostic::new(Code::Class, t.line, t.col, 5));
            }
            return Ok(false);
        };
        let pos = self.pos;
        self.nest.retain(|&e| e > pos);
        if self.depth_at(pos) >= macros::MAX_DEPTH {
            return Err(Diagnostic::syntax(
                &format!(
                    "マクロの展開の入れ子が {} 段を超えました。`{}` の再帰が止まらないのかもしれません",
                    macros::MAX_DEPTH,
                    def.name
                ),
                t.line,
                t.col,
            ));
        }
        let n = self.macros.expansions.get() + 1;
        self.macros.expansions.set(n);
        if n > macros::MAX_EXPANSIONS {
            return Err(Diagnostic::syntax(
                &format!(
                    "マクロの展開が {} 回を超えました。`{}` の再帰が止まらないのかもしれません",
                    macros::MAX_EXPANSIONS,
                    def.name
                ),
                t.line,
                t.col,
            ));
        }
        let start = pos + 1;
        // パターンの括弧は定義のときに対応を確かめてあり、`tt` も断片も対応の取れない閉じ括弧は
        // 食べないので、引数が呼び出しを囲む括弧の外に出ることはない。なので終わりを探して
        // 残りを全部なめる必要はない（呼び出しが多いと二乗で遅くなる）
        let end = self.eof_index();
        self.frag_err = None;
        self.frag_cache.clear();
        let mut found = None;
        for rule in &def.rules {
            let mut binds = Bindings::new();
            let mut i = start;
            if self.match_seq(&rule.matcher, end, &mut i, &mut binds) {
                found = Some((rule, binds, i));
                break;
            }
        }
        self.frag_cache.clear();
        let Some((rule, binds, stop)) = found else {
            if let Some(e) = self.frag_err.take() {
                return Err(e);
            }
            return Err(Diagnostic::syntax(
                &format!("マクロ `{}` のどの規則にも当てはまりません", def.name),
                t.line,
                t.col,
            ));
        };
        let mark = self.macros.fresh_mark();
        let mut out = macros::transcribe(&rule.template, &binds, mark, t.line, t.col)?;
        let next = self.at(stop).clone();
        let continues = matches!(
            next.tok,
            Tok::Plus
                | Tok::Minus
                | Tok::Star
                | Tok::Slash
                | Tok::Percent
                | Tok::Lt
                | Tok::Gt
                | Tok::Le
                | Tok::Ge
                | Tok::AndAnd
                | Tok::OrOr
                | Tok::Dot
                | Tok::LParen
                | Tok::LBracket
                | Tok::Is
                | Tok::With
        );
        // `class A { }` の次の行が `[` や `(` で始まっても、続きの式とはみなさない
        let ends_line = stop > start && self.at(stop - 1).tok == Tok::RBrace && next.line > self.at(stop - 1).line;
        if in_expr || (continues && !ends_line) {
            let paren = |tok| Token {
                tok,
                line: t.line,
                col: t.col,
            };
            out.insert(0, paren(Tok::LParen));
            out.push(paren(Tok::RParen));
        }
        let (removed, added) = (stop - pos, out.len());
        // 書き出しの範囲を覚える。もう通り過ぎた範囲は捨てる。前の書き出しの中で
        // 展開したら、新しい範囲は前の範囲に含まれるので、前の範囲を伸び縮みさせるだけでよい
        self.splices.retain(|&(s, m)| s + m > pos);
        let mut inside = false;
        for (s, m) in self.splices.iter_mut() {
            if *s <= pos {
                *m = (*m + added).saturating_sub(removed);
                inside = true;
            }
        }
        if !inside {
            self.splices.push((pos, added));
        }
        for e in self.nest.iter_mut() {
            *e = (*e + added).saturating_sub(removed);
        }
        self.nest.push(pos + added);
        for _ in pos..stop {
            self.rest.pop();
        }
        self.rest.extend(out.into_iter().rev());
        self.delta += added as isize - removed as isize;
        Ok(true)
    }

    /// パターンを toks[*i..end] に当てる。当てはまれば *i を進めて true
    fn match_seq(&mut self, ms: &[Matcher], end: usize, i: &mut usize, binds: &mut Bindings) -> bool {
        for (k, m) in ms.iter().enumerate() {
            match m {
                Matcher::Tok(want) => {
                    if *i < end && macros::tok_eq(&self.at(*i).tok, want) {
                        *i += 1;
                    } else {
                        return false;
                    }
                }
                Matcher::Frag(name, kind) => {
                    let next_is_block = matches!(
                        ms.get(k + 1),
                        Some(Matcher::Tok(Tok::LBrace)) | Some(Matcher::Frag(_, Frag::Block))
                    );
                    let Some((n, toks)) = self.match_frag(*kind, *i, end, !next_is_block) else {
                        return false;
                    };
                    binds.insert(name.clone(), Binding::One(toks, *kind == Frag::Expr));
                    *i += n;
                }
                Matcher::Rep(inner, sep, op) => {
                    let mut iters = Vec::new();
                    loop {
                        let save = *i;
                        if !iters.is_empty()
                            && let Some(s) = sep
                        {
                            if *i < end && macros::tok_eq(&self.at(*i).tok, s) {
                                *i += 1;
                            } else {
                                break;
                            }
                        }
                        let mut b = Bindings::new();
                        if self.match_seq(inner, end, i, &mut b) && *i > save {
                            iters.push(b);
                        } else {
                            *i = save;
                            break;
                        }
                    }
                    if *op == RepOp::Plus && iters.is_empty() {
                        return false;
                    }
                    macros::collect_rep(inner, iters, binds);
                }
            }
        }
        true
    }

    /// 断片が toks[i..end] の頭から何トークンぶん当てはまるかと、捕まえるトークン
    fn match_frag(&mut self, kind: Frag, i: usize, end: usize, allow_rec: bool) -> Option<Measured> {
        if i >= end {
            return None;
        }
        let t = &self.at(i).tok;
        let n = match kind {
            Frag::Ident => matches!(t, Tok::Ident(_)).then_some(1),
            Frag::Literal => match t {
                Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::True | Tok::False | Tok::Void => Some(1),
                Tok::Minus if i + 1 < end && matches!(self.at(i + 1).tok, Tok::Int(_) | Tok::Float(_)) => Some(2),
                _ => None,
            },
            Frag::Tt => {
                if macros::is_open(t) {
                    self.close_from(i, end).map(|c| c - i + 1)
                } else if macros::is_close(t) || *t == Tok::Eof {
                    None
                } else {
                    Some(1)
                }
            }
            Frag::Expr | Frag::Type | Frag::Block => {
                let key = (i, kind as u8, allow_rec);
                if let Some(hit) = self.frag_cache.get(&key) {
                    return hit.clone();
                }
                let r = self.measure(kind, i, end, allow_rec);
                self.frag_cache.insert(key, r.clone());
                return r;
            }
        }?;
        Some((n, self.range(i, i + n)))
    }

    /// 式・型・ブロックを読んでみて、元の列で何トークンぶんだったかと、
    /// 中のマクロを展開し終えたトークンを返す。展開済みのトークンを捕まえるので、
    /// 書き出した後で読み直しても中のマクロをもう一度展開することはない
    ///
    /// 残りのトークンを全部コピーすると呼び出しが多いときに二乗で遅くなるので、
    /// まず窓のぶんだけコピーして読み、窓の端まで読んでしまったら（窓で切れたかもしれないので）残り全部で読み直す
    fn measure(&mut self, kind: Frag, i: usize, end: usize, allow_rec: bool) -> Option<Measured> {
        let mut window = MEASURE_WINDOW;
        loop {
            let stop_at = end.min(i + window);
            let truncated = stop_at < end;
            let mut toks = self.range(i, stop_at);
            let eof = self.at(stop_at);
            toks.push(Token {
                tok: Tok::Eof,
                line: eof.line,
                col: eof.col,
            });
            let mut sub = Parser::new(toks, self.macros.clone());
            sub.trial = true;
            sub.consumed = Some(Vec::new());
            sub.local = self.local.clone();
            // マクロの引数の中なので一段深い
            sub.base_depth = self.depth_at(i) + 1;
            let r = match kind {
                Frag::Expr => sub.expr_with(allow_rec).map(|_| ()),
                Frag::Type => sub.type_expr().map(|_| ()),
                Frag::Block => sub.block().map(|_| ()),
                _ => unreachable!(),
            };
            // 窓の端の近くまで読んだか、読めなかったなら、窓で切れたせいかもしれない
            let near_edge = sub.rest.len() <= 8;
            if truncated && (r.is_err() || near_edge) {
                // 二度目は残り全部を読む（何度も読み直すと、入れ子のマクロの展開が掛け算で増える）
                window = end - i;
                continue;
            }
            if let Err(e) = r {
                // 入れ子の上限は「規則に当てはまらない」で隠さず、そのまま見せる
                if self.frag_err.is_none() || e.args.first().is_some_and(|a| a.contains("入れ子")) {
                    self.frag_err = Some(e);
                }
                return None;
            }
            let stop = sub.pos;
            // 中のマクロの書き出しの途中で終わったら、元の列での位置が決まらない
            if sub.splices.iter().any(|&(s, m)| s < stop && stop < s + m) {
                return None;
            }
            let raw = stop as isize - sub.delta;
            if raw <= 0 {
                return None;
            }
            return Some((raw as usize, sub.consumed.take().unwrap()));
        }
    }
}
