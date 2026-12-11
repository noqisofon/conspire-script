//! 再帰下降 + 優先順位上昇法のパーサー。
//!
//! Rust と同じく、`if` / `while` / `for` の条件の位置ではレコードリテラル
//! （`Piyo { ... }`）を読まない。`if done { ... }` の `{` をブロックと
//! 取り違えないため。

use crate::ast::*;
use crate::diag::{Code, Diagnostic};
use crate::lexer::{Tok, Token};
use std::rc::Rc;

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
}

type PResult<T> = Result<T, Diagnostic>;

pub fn parse_program(toks: Vec<Token>) -> PResult<Vec<Stmt>> {
    let mut p = Parser { toks, pos: 0 };
    let (stmts, tail) = p.block_body(true)?;
    let mut stmts = stmts;
    if let Some(e) = tail {
        stmts.push(Stmt::Expr(*e));
    }
    Ok(stmts)
}

/// REPL 用：最後の式の値も返したいので、末尾の式を分けて返す
pub fn parse_repl(toks: Vec<Token>) -> PResult<(Vec<Stmt>, Option<Box<Expr>>)> {
    let mut p = Parser { toks, pos: 0 };
    p.block_body(true)
}

fn ends_with_block(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::If { .. } | ExprKind::Block(..) | ExprKind::For { .. } | ExprKind::While { .. }
    )
}

fn capitalized(s: &str) -> bool {
    s.chars().next().map_or(false, |c| c.is_uppercase())
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        let i = (self.pos + n).min(self.toks.len() - 1);
        &self.toks[i].tok
    }
    fn cur(&self) -> &Token {
        &self.toks[self.pos]
    }
    fn advance(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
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
        let (stmts, tail) = self.block_body(false)?;
        self.expect(&Tok::RBrace, "`}`")?;
        Ok(Expr {
            kind: ExprKind::Block(stmts, tail),
            line: t.line,
            col: t.col,
        })
    }

    fn skip_decorators(&mut self) -> PResult<()> {
        // `@alibi("...")` は M0 では読み飛ばす
        while self.eat(&Tok::At) {
            self.ident("注釈の名前")?;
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
                        Tok::Eof => return self.err("`)` が必要です"),
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    fn statement(&mut self) -> PResult<StmtOrTail> {
        self.skip_decorators()?;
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
                let body = Rc::new(self.block()?);
                Ok(StmtOrTail::Stmt(Stmt::Function {
                    name,
                    params,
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
                let body = Rc::new(self.block()?);
                Ok(StmtOrTail::Stmt(Stmt::Method {
                    name,
                    qualifier,
                    params,
                    body,
                    doc: None,
                    line: t.line,
                }))
            }
            Tok::Record => {
                self.advance();
                let name = self.ident("レコード名")?;
                let parent = if self.eat(&Tok::Colon) {
                    Some(self.ident("親のレコード名")?)
                } else {
                    None
                };
                self.expect(&Tok::LBrace, "`{`")?;
                let mut fields = Vec::new();
                while !self.check(&Tok::RBrace) {
                    let fname = self.ident("フィールド名")?;
                    let ty = if self.eat(&Tok::Colon) {
                        self.type_expr()?
                    } else {
                        TypeExpr::Any
                    };
                    fields.push(Param { name: fname, ty });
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
                self.advance();
                let name = self.ident("モジュール名")?;
                self.expect_semi()?;
                Ok(StmtOrTail::Stmt(Stmt::Import { name, line: t.line }))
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
            out.push(Param { name, ty });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen, "`)`")?;
        Ok(out)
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
        let name = self.ident("型の名前")?;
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

    /// `is` の直後。素の名前は型として読む（`is string s`、`is Piyo`）。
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
        self.or_expr(allow_rec)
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
        let mut fields = Vec::new();
        while !self.check(&Tok::RBrace) {
            let t = self.cur().clone();
            let name = self.ident("フィールド名")?;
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
        while i < self.toks.len() {
            match self.toks[i].tok {
                Tok::LParen => depth += 1,
                Tok::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(self.toks.get(i + 1).map(|t| &t.tok), Some(Tok::Arrow));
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
        let t = self.cur().clone();
        let mk = |kind| {
            Ok(Expr {
                kind,
                line: t.line,
                col: t.col,
            })
        };
        match t.tok.clone() {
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
                        }],
                        body,
                    });
                }
                // `new Piyo()` は知らない子
                if name == "new" {
                    if let Tok::Ident(ty) = self.peek_at(1).clone() {
                        return Err(Diagnostic::new(Code::NewOperator, t.line, t.col, 3).arg(&ty));
                    }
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
