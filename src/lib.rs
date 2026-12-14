//! ConspireScript の処理系（M0：木を辿るインタプリタ）。

pub mod ast;
pub mod builtins;
pub mod diag;
pub mod interp;
pub mod lexer;
pub mod parser;
pub mod value;

pub use interp::Interp;
use value::Value;

/// ソースを読んで実行する
pub fn run_source(it: &mut Interp, src: &str) -> Result<(), diag::Diagnostic> {
    let toks = lexer::tokenize(src)?;
    let prog = parser::parse_program(toks)?;
    it.run(&prog)
}

/// REPL：最後の式の値を返す（void なら None）
pub fn eval_repl(it: &mut Interp, src: &str) -> Result<Option<Value>, diag::Diagnostic> {
    let toks = lexer::tokenize(src)?;
    let (stmts, tail) = parser::parse_repl(toks)?;
    let v = it.run_repl(&stmts, tail.as_deref())?;
    Ok(if matches!(v, Value::Void) { None } else { Some(v) })
}

/// テスト用：実行して console.log の出力を返す
pub fn run_capture(src: &str) -> Result<String, diag::Diagnostic> {
    let mut it = Interp::new("test.csp");
    it.captured = Some(String::new());
    run_source(&mut it, src)?;
    Ok(it.captured.take().unwrap())
}
