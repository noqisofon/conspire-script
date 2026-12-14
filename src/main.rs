//! `conspire` コマンド。
//!
//! ```sh
//! conspire main.csp
//! conspire --check=constable main.csp
//! conspire --unchecked main.csp
//! conspire --repl
//! conspire interrogate C0001
//! ```

use conspire::{Interp, diag, run_source};
use std::io::{BufRead, Write};

const USAGE: &str = "使い方:
  conspire <file.csp>                    実行する
  conspire --check=constable <file.csp>  巡査に詳しく事情を聞く
  conspire --unchecked <file.csp>        実行前の静的検査を飛ばす（実行時の検査は残る）
  conspire --repl                        対話モード
  conspire interrogate <C0001>           エラー番号の説明";

fn main() {
    // 深い（末尾でない）再帰でも落ちないよう、大きなスタックのスレッドで動かす。
    // スレッドのない環境（wasm32-wasip1）ではそのまま動かす。
    let code = if cfg!(target_family = "wasm") {
        real_main()
    } else {
        std::thread::Builder::new()
            .stack_size(512 * 1024 * 1024)
            .spawn(real_main)
            .expect("thread")
            .join()
            .unwrap_or(101)
    };
    std::process::exit(code);
}

fn real_main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut constable = false;
    let mut repl = false;
    let mut unchecked = false;
    let mut file = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--repl" => repl = true,
            "--unchecked" => unchecked = true,
            "--check=constable" => constable = true,
            "--check=inspector" | "--check=profiler" => {
                eprintln!("{} はまだ着任していません。", &a[8..]);
                return 2;
            }
            "-h" | "--help" => {
                println!("{}", USAGE);
                return 0;
            }
            "interrogate" => {
                let code = args.get(i + 1).map(String::as_str).unwrap_or("");
                return match diag::explain(code) {
                    Some(text) => {
                        println!("{}", text);
                        0
                    }
                    None => {
                        eprintln!("`{}` という番号は知りません。", code);
                        2
                    }
                };
            }
            _ if file.is_none() && !a.starts_with('-') => file = Some(a.clone()),
            _ => {
                eprintln!("{}", USAGE);
                return 2;
            }
        }
        i += 1;
    }

    if repl {
        return run_repl(constable, unchecked);
    }
    let Some(path) = file else {
        eprintln!("{}", USAGE);
        return 2;
    };
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{} を読めません: {}", path, e);
            return 2;
        }
    };
    let mut it = Interp::new(&path);
    it.static_check = !unchecked;
    match run_source(&mut it, &src) {
        Ok(()) => 0,
        Err(d) => {
            report(&d, &path, &src, constable);
            1
        }
    }
}

fn report(d: &diag::Diagnostic, file: &str, src: &str, constable: bool) {
    // import したモジュールの中で起きたなら、そのファイルを見せる
    let other;
    let (file, src) = match d.file.as_deref() {
        Some(f) if f.as_str() != file => {
            other = std::fs::read_to_string(f).unwrap_or_default();
            (f.as_str(), other.as_str())
        }
        _ => (file, src),
    };
    if constable && !d.is_runtime() {
        eprintln!("{}", d.render_constable(file, src));
    } else {
        eprintln!("{}", d.render_short(file));
    }
}

fn depth(src: &str) -> i32 {
    let mut d = 0;
    let mut in_str: Option<char> = None;
    let mut escaped = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        if in_line_comment {
            if c == '\n' {
                in_line_comment = false;
            }
            continue;
        }
        if in_block_comment {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                in_block_comment = false;
            }
            continue;
        }
        if let Some(q) = in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                in_str = None;
            }
            continue;
        }
        match c {
            '/' if chars.peek() == Some(&'/') => {
                chars.next();
                in_line_comment = true;
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                in_block_comment = true;
            }
            '\'' | '"' => in_str = Some(c),
            '{' | '(' | '[' => d += 1,
            '}' | ')' | ']' => d -= 1,
            _ => {}
        }
    }
    if in_block_comment { d.max(0) + 1 } else { d }
}

fn run_repl(constable: bool, unchecked: bool) -> i32 {
    println!("ConspireScript M0 — 陰謀の相談はこちら（終了は Ctrl-D）");
    let mut it = Interp::new("repl");
    it.static_check = !unchecked;
    let stdin = std::io::stdin();
    let mut buf = String::new();
    loop {
        print!("{}", if buf.is_empty() { "conspire> " } else { "      ... " });
        std::io::stdout().flush().ok();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            println!();
            return 0;
        }
        buf.push_str(&line);
        if depth(&buf) > 0 {
            continue;
        }
        let src = std::mem::take(&mut buf);
        if src.trim().is_empty() {
            continue;
        }
        match conspire::eval_repl(&mut it, &src) {
            Ok(Some(v)) => println!("{}", v.repr()),
            Ok(None) => {}
            Err(d) => report(&d, "repl", &src, constable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::depth;

    #[test]
    fn repl_depth_ignores_comments_and_handles_escaped_backslashes() {
        assert_eq!(depth("// (\n1"), 0);
        assert_eq!(depth("/* { ( */ 1"), 0);
        assert!(depth("/* unclosed") > 0);
        assert_eq!(depth("let s = '\\\\'; (1)"), 0);
        assert_eq!(depth("let s = '\\\\'; ("), 1);
        assert_eq!(depth("let s = '\\'';"), 0);
    }
}
