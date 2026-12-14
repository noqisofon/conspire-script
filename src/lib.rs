//! ConspireScript の処理系（M0：木を辿るインタプリタ）。

pub mod ast;
pub mod builtins;
pub mod check;
pub mod diag;
pub mod interp;
pub mod lexer;
pub mod macros;
pub mod module;
pub mod parser;
pub mod strings;
pub mod value;

pub use interp::Interp;
use value::Value;

/// ソースを読んで実行する
pub fn run_source(it: &mut Interp, src: &str) -> Result<(), diag::Diagnostic> {
    let toks = lexer::tokenize(src)?;
    let prog = parser::parse_program_with(toks, it.macros.clone())?;
    module::run_main(it, &prog, None)?;
    Ok(())
}

/// REPL：最後の式の値を返す（void なら None）
pub fn eval_repl(it: &mut Interp, src: &str) -> Result<Option<Value>, diag::Diagnostic> {
    let toks = lexer::tokenize(src)?;
    let (stmts, tail) = parser::parse_repl_with(toks, it.macros.clone())?;
    let v = module::run_main(it, &stmts, tail.as_deref())?;
    Ok(if matches!(v, Value::Void) { None } else { Some(v) })
}

/// テスト用：実行して console.log の出力を返す
pub fn run_capture(src: &str) -> Result<String, diag::Diagnostic> {
    run_capture_with(src, true)
}

/// テスト用：ファイルを実行して console.log の出力を返す（import はそのファイルから見たパス）
pub fn run_file_capture(path: &str) -> Result<String, diag::Diagnostic> {
    let src = std::fs::read_to_string(path)
        .map_err(|e| diag::Diagnostic::runtime(format!("{} を読めません: {}", path, e), 0))?;
    let mut it = Interp::new(path);
    it.captured = Some(String::new());
    run_source(&mut it, &src)?;
    Ok(it.captured.take().unwrap())
}

/// テスト用：`file` に書かれたものとして `src` を実行する（import は `file` から見たパス。ファイルは無くてよい）
pub fn run_capture_in(file: &str, src: &str) -> Result<String, diag::Diagnostic> {
    let mut it = Interp::new(file);
    it.captured = Some(String::new());
    run_source(&mut it, src)?;
    Ok(it.captured.take().unwrap())
}

/// テスト用：静的検査の有無を選んで実行する（false なら `--unchecked` と同じ）
pub fn run_capture_with(src: &str, static_check: bool) -> Result<String, diag::Diagnostic> {
    let mut it = Interp::new("test.csp");
    it.static_check = static_check;
    it.captured = Some(String::new());
    run_source(&mut it, src)?;
    Ok(it.captured.take().unwrap())
}
