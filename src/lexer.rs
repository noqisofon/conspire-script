//! 字句解析器。
//!
//! 識別子の末尾にだけ `?` と `!` を許す（`eq?`、`setName!`）。
//! JS の手癖（`var`、`==`、三項演算子など）は「知らない子」として
//! constable の診断に回す。

use crate::diag::{Code, Diagnostic};
use num_bigint::BigInt;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(BigInt),
    Float(f64),
    Str(String),
    // keywords
    Let,
    LetBang,
    Function,
    Method,
    Generic,
    Record,
    If,
    Else,
    Is,
    For,
    In,
    While,
    True,
    False,
    Void,
    With,
    Import,
    Export,
    Return,
    // punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Colon,
    Dot,
    Ellipsis,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Lt,
    Gt,
    Le,
    Ge,
    Assign,
    Arrow,
    AndAnd,
    OrOr,
    Bang,
    Pipe,
    At,
    /// 名前の直前の `?`（レコードの省略できるフィールド `?wings: Integer`）。
    /// それ以外の場所では三項演算子の打ち間違いとして C0005 にする
    Question,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
    pub col: u32,
}

pub struct Lexer<'a> {
    src: &'a [char],
    pos: usize,
    line: u32,
    col: u32,
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, Diagnostic> {
    let chars: Vec<char> = src.chars().collect();
    let mut lx = Lexer {
        src: &chars,
        pos: 0,
        line: 1,
        col: 1,
    };
    let mut out = Vec::new();
    loop {
        let t = lx.next_token()?;
        let eof = t.tok == Tok::Eof;
        out.push(t);
        if eof {
            break;
        }
    }
    Ok(out)
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<char> {
        self.src.get(self.pos).copied()
    }
    fn peek_at(&self, n: usize) -> Option<char> {
        self.src.get(self.pos + n).copied()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.src.get(self.pos).copied()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn skip_trivia(&mut self) -> Result<(), Diagnostic> {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some('/') if self.peek_at(1) == Some('*') => {
                    let (l, c) = (self.line, self.col);
                    self.bump();
                    self.bump();
                    loop {
                        match self.peek() {
                            None => return Err(Diagnostic::syntax("閉じられていないコメントがあります", l, c)),
                            Some('*') if self.peek_at(1) == Some('/') => {
                                self.bump();
                                self.bump();
                                break;
                            }
                            _ => {
                                self.bump();
                            }
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn next_token(&mut self) -> Result<Token, Diagnostic> {
        self.skip_trivia()?;
        let (line, col) = (self.line, self.col);
        let mk = |tok| Ok(Token { tok, line, col });
        let c = match self.peek() {
            None => return mk(Tok::Eof),
            Some(c) => c,
        };

        if is_ident_start(c) {
            return self.ident(line, col);
        }
        if c.is_ascii_digit() {
            return self.number(line, col);
        }
        if c == '\'' || c == '"' {
            return self.string(line, col);
        }

        self.bump();
        let two = |lx: &mut Self, next: char| -> bool {
            if lx.peek() == Some(next) {
                lx.bump();
                true
            } else {
                false
            }
        };
        let tok = match c {
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            '{' => Tok::LBrace,
            '}' => Tok::RBrace,
            '[' => Tok::LBracket,
            ']' => Tok::RBracket,
            ',' => Tok::Comma,
            ';' => Tok::Semi,
            ':' => Tok::Colon,
            '@' => Tok::At,
            '+' => Tok::Plus,
            '-' => Tok::Minus,
            '*' => Tok::Star,
            '/' => Tok::Slash,
            '%' => Tok::Percent,
            '.' => {
                if self.peek() == Some('.') && self.peek_at(1) == Some('.') {
                    self.bump();
                    self.bump();
                    Tok::Ellipsis
                } else {
                    Tok::Dot
                }
            }
            '<' => {
                if two(self, '=') {
                    Tok::Le
                } else {
                    Tok::Lt
                }
            }
            '>' => {
                if two(self, '=') {
                    Tok::Ge
                } else {
                    Tok::Gt
                }
            }
            '=' => {
                if two(self, '=') {
                    let strict = two(self, '=');
                    let op = if strict { "===" } else { "==" };
                    return Err(Diagnostic::new(Code::DoubleEquals, line, col, op.len()).arg(op));
                } else if two(self, '>') {
                    Tok::Arrow
                } else {
                    Tok::Assign
                }
            }
            '!' => {
                if two(self, '=') {
                    let strict = two(self, '=');
                    let op = if strict { "!==" } else { "!=" };
                    return Err(Diagnostic::new(Code::NotEquals, line, col, op.len()).arg(op));
                }
                Tok::Bang
            }
            '&' => {
                if two(self, '&') {
                    Tok::AndAnd
                } else {
                    return Err(Diagnostic::syntax("`&` は使えません。`&&` のことですか？", line, col));
                }
            }
            '|' => {
                if two(self, '|') {
                    Tok::OrOr
                } else {
                    Tok::Pipe
                }
            }
            '?' => {
                if self.peek() == Some('?') {
                    return Err(Diagnostic::new(Code::NullishCoalescing, line, col, 2));
                }
                if self.peek() == Some('.') {
                    return Err(Diagnostic::syntax(
                        "`?.`（オプショナルチェーン）はまだありません。`is void` で分岐してください",
                        line,
                        col,
                    ));
                }
                if self.peek().is_some_and(is_ident_start) {
                    Tok::Question
                } else {
                    return Err(Diagnostic::new(Code::Ternary, line, col, 1));
                }
            }
            other => return Err(Diagnostic::syntax(&format!("知らない文字です: `{}`", other), line, col)),
        };
        mk(tok)
    }

    fn ident(&mut self, line: u32, col: u32) -> Result<Token, Diagnostic> {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if is_ident_char(c) {
                s.push(c);
                self.bump();
            } else {
                break;
            }
        }
        // 末尾の `?` / `!` は名前の一部。ただし `?.` `??` `!=` は別物。
        match (self.peek(), self.peek_at(1)) {
            (Some('?'), next) if next != Some('.') && next != Some('?') => {
                s.push('?');
                self.bump();
            }
            (Some('!'), next) if next != Some('=') => {
                s.push('!');
                self.bump();
            }
            _ => {}
        }
        let len = s.chars().count();
        let tok = match s.as_str() {
            "let" => {
                if self.peek() == Some('!') {
                    self.bump();
                    Tok::LetBang
                } else {
                    Tok::Let
                }
            }
            "let!" => Tok::LetBang,
            // 構想メモの例に `const` があるので、`let` の別名として受け付ける
            "const" => Tok::Let,
            "function" => Tok::Function,
            "method" => Tok::Method,
            "generic" => Tok::Generic,
            "record" => Tok::Record,
            "if" => Tok::If,
            "else" => Tok::Else,
            "is" => Tok::Is,
            "for" => Tok::For,
            "in" => Tok::In,
            "while" => Tok::While,
            "true" => Tok::True,
            "false" => Tok::False,
            "void" => Tok::Void,
            "with" => Tok::With,
            "import" => Tok::Import,
            "export" => Tok::Export,
            "return" => Tok::Return,
            // 知らない子たち
            "var" => return Err(Diagnostic::new(Code::Var, line, col, len)),
            "typeof" | "instanceof" => return Err(Diagnostic::new(Code::TypeofInstanceof, line, col, len).arg(&s)),
            "null" | "undefined" => return Err(Diagnostic::new(Code::NullUndefined, line, col, len).arg(&s)),
            "this" => return Err(Diagnostic::new(Code::This, line, col, len)),
            // `class` は corpse のマクロ。マクロがなければパーサーが C0013 にする
            _ => Tok::Ident(s),
        };
        Ok(Token { tok, line, col })
    }

    fn number(&mut self, line: u32, col: u32) -> Result<Token, Diagnostic> {
        let mut s = String::new();
        let mut is_float = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                s.push(c);
                self.bump();
            } else if c == '_' {
                self.bump();
            } else if c == '.' && !is_float && self.peek_at(1).map_or(false, |d| d.is_ascii_digit()) {
                is_float = true;
                s.push(c);
                self.bump();
            } else if (c == 'e' || c == 'E')
                && (self.peek_at(1).map_or(false, |d| d.is_ascii_digit())
                    || (matches!(self.peek_at(1), Some('+') | Some('-'))
                        && self.peek_at(2).map_or(false, |d| d.is_ascii_digit())))
            {
                is_float = true;
                s.push(c);
                self.bump();
                if let Some(sign) = self.peek() {
                    if sign == '+' || sign == '-' {
                        s.push(sign);
                        self.bump();
                    }
                }
            } else {
                break;
            }
        }
        let tok = if is_float {
            Tok::Float(
                s.parse()
                    .map_err(|_| Diagnostic::syntax("数値が読めません", line, col))?,
            )
        } else {
            Tok::Int(
                s.parse()
                    .map_err(|_| Diagnostic::syntax("数値が読めません", line, col))?,
            )
        };
        Ok(Token { tok, line, col })
    }

    fn string(&mut self, line: u32, col: u32) -> Result<Token, Diagnostic> {
        let quote = self.bump().unwrap();
        let mut s = String::new();
        loop {
            match self.bump() {
                None => return Err(Diagnostic::syntax("閉じられていない文字列があります", line, col)),
                Some(c) if c == quote => break,
                Some('\\') => {
                    let e = self
                        .bump()
                        .ok_or_else(|| Diagnostic::syntax("閉じられていない文字列があります", line, col))?;
                    s.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        '0' => '\0',
                        other => other,
                    });
                }
                Some(c) => s.push(c),
            }
        }
        Ok(Token {
            tok: Tok::Str(s),
            line,
            col,
        })
    }
}
