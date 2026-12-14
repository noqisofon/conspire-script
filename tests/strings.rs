//! 文字列ライブラリのテスト（考え方は SRFI 152、名前は JS の String）。

use conspire::diag::Code;
use conspire::{run_capture, run_capture_with};

fn run(src: &str) -> String {
    match run_capture(src) {
        Ok(out) => out,
        Err(d) => panic!("失敗しました: {}", d.render_short("test.csp")),
    }
}

/// 静的検査で止まること
fn rejects(src: &str, code: Code) -> String {
    match run_capture(src) {
        Ok(out) => panic!("{:?} を期待しましたが成功しました: {}", code, out),
        Err(d) => {
            assert_eq!(d.code, code, "{}", d.render_short("test.csp"));
            d.render_short("test.csp")
        }
    }
}

/// 実行時のエラーで止まること（静的検査は外す）
fn runtime_error(src: &str) -> String {
    match run_capture_with(src, false) {
        Ok(out) => panic!("エラーを期待しましたが成功しました: {}", out),
        Err(d) => {
            assert_eq!(d.code, Code::Runtime, "{}", d.render_short("test.csp"));
            d.args[0].clone()
        }
    }
}

// ---------------------------------------------------------------- 長さと添字

#[test]
fn length_and_indices_count_code_points() {
    // JS なら '🍣'.length は 2（UTF-16）だが、ここではコードポイントで 1
    assert_eq!(run("console.log('🍣すし'.length, 'abc'.length, ''.length);"), "3 3 0\n");
    assert_eq!(run("console.log('🍣すし'[1], '🍣すし'.slice(1, 2));"), "す す\n");
    assert_eq!(run("console.log(''.empty?, 'a'.empty?);"), "true false\n");
}

#[test]
fn at_counts_from_the_end_and_returns_void_outside() {
    assert_eq!(
        run("let s = 'ぴよこ'; console.log(s.at(0), s.at(-1), s.at(3), s.at(-4));"),
        "ぴ こ void void\n"
    );
}

#[test]
fn code_points() {
    assert_eq!(
        run(
            "console.log('あa'.codePointAt(0), 'a'.codePointAt(1), 'あa'.codePoints, String.fromCodePoint(12404, 12424));"
        ),
        "12354 void [12354, 97] ぴよ\n"
    );
    assert!(runtime_error("String.fromCodePoint(55296);").contains("コードポイントではありません"));
    assert_eq!(run("console.log('ぴよ'.chars);"), "['ぴ', 'よ']\n");
}

// ---------------------------------------------------------------- 部分文字列

#[test]
fn slice_take_drop() {
    assert_eq!(
        run(
            "let s = 'conspire'; console.log(s.slice(3), s.slice(0, 3), s.slice(8), s.take(3), s.drop(3), s.takeRight(4), s.dropRight(4));"
        ),
        "spire con  con spire pire cons\n"
    );
}

#[test]
fn indices_out_of_range_are_errors() {
    // SRFI と同じく、範囲外や負の添字は黙って丸めない
    assert!(runtime_error("'abc'.slice(4);").contains("添字 4 は範囲外です（長さ 3）"));
    assert!(runtime_error("'abc'.slice(-1);").contains("範囲外"));
    assert!(runtime_error("'abc'.slice(2, 1);").contains("より後ろ"));
    assert!(runtime_error("'abc'.take(5);").contains("範囲外"));
    assert!(runtime_error("'abc'.indexOf('a', 9);").contains("範囲外"));
}

// ---------------------------------------------------------------- 探す

#[test]
fn index_of_returns_void_when_not_found() {
    assert_eq!(
        run("let s = 'ぴよぴよ'; console.log(s.indexOf('よ'), s.indexOf('よ', 2), s.indexOf('x'), s.indexOf(''));"),
        "1 3 void 0\n"
    );
    assert_eq!(
        run(
            "let s = 'ぴよぴよ'; console.log(s.lastIndexOf('ぴ'), s.lastIndexOf('ぴ', 1), s.lastIndexOf('x'), s.lastIndexOf('よぴ', 1));"
        ),
        "2 0 void 1\n"
    );
}

#[test]
fn predicates_end_with_question_mark() {
    assert_eq!(
        run(
            "let s = 'dossier'; console.log(s.includes?('ss'), s.includes?('d', 1), s.startsWith?('do'), s.startsWith?('ss', 2), s.endsWith?('er'), s.endsWith?('do', 2), s.contains?('x'));"
        ),
        "true false true true true true false\n"
    );
}

#[test]
fn search_with_predicates() {
    assert_eq!(
        run("let s = 'ab1c2'; let digit? = c => c >= '0' && c <= '9';\n\
             console.log(s.findIndex(digit?), s.findIndex(digit?, 3), s.findLastIndex(digit?), 'abc'.findIndex(digit?), s.find(digit?), s.count(digit?), s.any?(digit?), s.all?(digit?));"),
        "2 4 4 void 1 2 true false\n"
    );
    assert!(runtime_error("'a'.findIndex(c => 1);").contains("Boolean を返してください"));
}

// ---------------------------------------------------------------- 一文字ずつ

#[test]
fn map_filter_reduce_over_characters() {
    assert_eq!(
        run(
            "let s = 'a-b'; console.log(s.map(c => c + c), s.filter(c => !eq?(c, '-')), s.reduce('', (acc, c) => c + acc), s.reverse);"
        ),
        "aa--bb ab b-a b-a\n"
    );
    assert!(runtime_error("'a'.map(c => 1);").contains("String を返してください"));
}

// ---------------------------------------------------------------- 作る

#[test]
fn pad_does_not_truncate() {
    // JS と同じ。SRFI の string-pad は長い文字列を切り詰めるが、ここでは切り詰めない
    assert_eq!(
        run(
            "console.log('5'.padStart(3, '0'), '5'.padEnd(3), '|', 'abcd'.padStart(2), 'x'.padStart(6, 'ab'), 'x'.padStart(3, ''));"
        ),
        "005 5   | abcd ababax x\n"
    );
    assert!(runtime_error("'x'.padStart(-1);").contains("0 以上"));
}

#[test]
fn trim_with_or_without_predicate() {
    assert_eq!(
        run(
            "console.log('[' + '  a b \\n'.trim() + ']', '[' + '  a '.trimStart() + ']', '[' + '  a '.trimEnd() + ']');"
        ),
        "[a b] [a ] [  a]\n"
    );
    assert_eq!(
        run(
            "let zero? = c => eq?(c, '0'); console.log('00120'.trim(zero?), '00120'.trimStart(zero?), '00120'.trimEnd(zero?));"
        ),
        "12 120 0012\n"
    );
}

#[test]
fn case_repeat_concat() {
    assert_eq!(
        run(
            "console.log('Piyo'.toUpperCase(), 'Piyo'.toLowerCase(), 'ぴよ'.repeat(2), ''.repeat(3), 'a'.concat('b', 'c'), 'a'.concat());"
        ),
        "PIYO piyo ぴよぴよ  abc a\n"
    );
    assert!(runtime_error("'a'.repeat(-1);").contains("0 以上"));
    assert!(runtime_error("'a'.concat('b', 1);").contains("2 番目が Integer"));
}

#[test]
fn replace_is_first_only_and_replace_all_is_every() {
    assert_eq!(
        run("let s = 'a.b.c'; console.log(s.replace('.', '/'), s.replaceAll('.', '/'), s.replace('x', '/'));"),
        "a/b.c a/b/c a.b.c\n"
    );
}

#[test]
fn split_and_lines() {
    assert_eq!(
        run("console.log('a,b,,c'.split(','), 'ぴよ'.split(''), ''.split(','), 'a\\nb'.lines);"),
        "['a', 'b', '', 'c'] ['ぴ', 'よ'] [''] ['a', 'b']\n"
    );
}

// ---------------------------------------------------------------- 静的検査と型

#[test]
fn results_carry_types_for_the_checker() {
    // length は Integer と分かるので、そのまま足せる
    assert_eq!(run("let n: Integer = 'abc'.length + 1; console.log(n);"), "4\n");
    rejects("let n: String = 'abc'.length;", Code::TypeMismatch);
    rejects("let b: Integer = 'abc'.startsWith?('a');", Code::TypeMismatch);
    rejects("if 'abc'.length { 1 };", Code::NonBooleanCondition);
}

#[test]
fn not_found_must_be_checked_with_is() {
    // indexOf は Integer | void。確かめずに足すと実行前に止まる
    let msg = rejects("let i = 'abc'.indexOf('b'); console.log(i + 1);", Code::MaybeVoid);
    assert!(msg.contains("`i` may be void"), "{}", msg);
    rejects("console.log('abc'.at(5).length);", Code::MaybeVoid);
    // is で確かめれば通る
    assert_eq!(
        run("let i = 'abc'.indexOf('b'); console.log(if i is void { 'なし' } else { i + 1 });"),
        "2\n"
    );
    assert_eq!(run("let i = 'abc'.indexOf('x'); console.log(i.orElse(-1));"), "-1\n");
}

#[test]
fn user_methods_can_extend_string_functions() {
    // 組み込みも普通の総称関数なので、利用者の型にも足せる。戻り値の型が分からない方は黙る
    assert_eq!(
        run(
            "record Rope { parts: List }\nmethod length(r: Rope) { r.parts.map(p => p.length).reduce(0, (a, b) => a + b) }\nconsole.log(Rope { parts: ['ab', 'c'] }.length + 1);"
        ),
        "4\n"
    );
}

#[test]
fn around_methods_make_return_types_unknown() {
    // :around は戻り値を差し替えられるので、組み込みの戻り値の型を信じない
    assert_eq!(
        run("method indexOf :around (s: String, t: String) { 0 }\nconsole.log('x'.indexOf('y') + 1);"),
        "1\n"
    );
    assert_eq!(
        run("method length :around (s: String) { 'abc' }\nconsole.log('x'.length.toUpperCase());"),
        "ABC\n"
    );
    // アクセサも同じ
    assert_eq!(
        run("record P { n: Integer }\nmethod n :around (p: P) { 'ぴよ' }\nconsole.log(P { n: 1 }.n.length);"),
        "2\n"
    );
}

#[test]
fn huge_lengths_are_errors_not_aborts() {
    assert!(runtime_error("'x'.padStart(1000000000000);").contains("大きすぎます"));
    assert!(runtime_error("'x'.padEnd(1000000000000, 'ab');").contains("大きすぎます"));
    // 文字数は上限内でも、多バイトの文字で埋めるとバイト数が上限を超える
    assert!(runtime_error("'x'.padStart(400000000, '🍣');").contains("大きすぎます"));
}
