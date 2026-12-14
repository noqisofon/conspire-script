//! マクロ（macro_rules 方式）と corpse の `class` のテスト。

use conspire::diag::Code;
use conspire::{Interp, eval_repl, run_capture};

fn run(src: &str) -> String {
    match run_capture(src) {
        Ok(out) => out,
        Err(d) => panic!("失敗しました: {}", d.render_short("test.csp")),
    }
}

fn error(src: &str) -> (Code, String) {
    match run_capture(src) {
        Ok(out) => panic!("エラーを期待しましたが成功しました: {}", out),
        Err(d) => (d.code, d.render_short("test.csp")),
    }
}

#[test]
fn expression_and_block_fragments() {
    let src = "
        macro unless {
          ($cond:expr $body:block) => { if !$cond $body }
        }
        let done = false;
        unless done { console.log('まだ'); }
        unless 1 > 2 { console.log('1 は 2 より大きくない'); }
        let label = unless done { 'ラベル' };
        console.log(label);
    ";
    assert_eq!(run(src), "まだ\n1 は 2 より大きくない\nラベル\n");
}

#[test]
fn expression_fragments_keep_their_precedence() {
    // `$x` は ( ) で包まれるので、`$x * 10` は (1 + 2) * 10
    let src = "
        macro tens { { ($($x:expr),*) } => { [$($x * 10),*] } }
        console.log(tens(1, 2, 1 + 2));
        console.log(tens());
    ";
    assert_eq!(run(src), "[10, 20, 30]\n[]\n");
}

#[test]
fn call_like_macros_match_the_parentheses_in_the_pattern() {
    // パターンの外側の括弧は区切り。`swap(a, b)` の ( ) はパターンに書く
    let src = "
        macro twice { { ($e:expr) } => { $e + $e } }
        console.log(twice(3), twice(1 + 2) * 2);
        twice(1 + 2) * 2;
        console.log(twice(1 + 2).toString());
    ";
    assert_eq!(run(src), "6 12\n6\n");
}

#[test]
fn template_bindings_do_not_capture_user_names() {
    // 衛生的でなければ `let tmp = tmp; ...` になって O O が出る
    let src = "
        macro swap {
          { ($a:ident, $b:ident) } => { let tmp = $a; let $a = $b; let $b = tmp; }
        }
        let tmp = 'T';
        let other = 'O';
        swap(tmp, other);
        console.log(tmp, other);
    ";
    assert_eq!(run(src), "O T\n");
}

#[test]
fn template_bindings_do_not_shadow_user_expressions() {
    let src = "
        macro double { { ($e:expr) } => { { let x = $e; x + x } } }
        let x = 5;
        console.log(double(x + 1), x);
    ";
    assert_eq!(run(src), "12 5\n");
}

#[test]
fn template_bindings_are_invisible_outside() {
    let (code, msg) = error(
        "
        macro defineX { {} => { let x = 1; } }
        defineX;
        console.log(x);
    ",
    );
    assert_eq!(code, Code::Runtime, "{}", msg);
}

#[test]
fn bindings_named_by_the_caller_are_visible() {
    let src = "
        macro define { { ($n:ident = $v:expr) } => { let $n = $v; } }
        define(answer = 6 * 7);
        console.log(answer);
    ";
    assert_eq!(run(src), "42\n");
}

#[test]
fn free_names_refer_to_the_call_site() {
    // 関数の定義は外から見え（Rust の macro_rules の項目と同じ）、
    // 束縛されていない名前は呼び出し側の名前を指す
    let src = "
        macro defineHelper { {} => { function helper() { 42 } } }
        defineHelper;
        macro callGreet { {} => { greet('ぴよ') } }
        function greet(n) { 'こんにちは ' + n }
        console.log(helper(), callGreet);
    ";
    assert_eq!(run(src), "42 こんにちは ぴよ\n");
}

#[test]
fn recursive_macros_with_token_trees() {
    let src = "
        macro count {
          { () } => { 0 }
          { ($x:tt $($rest:tt)*) } => { 1 + count($($rest)*) }
        }
        console.log(count(a b (c d) [e, f] 1));
    ";
    assert_eq!(run(src), "5\n");
}

#[test]
fn macros_inside_fragments_are_expanded() {
    let src = "
        macro list { { ($($x:expr),*) } => { [$($x),*] } }
        macro twice { { ($e:expr) } => { $e + $e } }
        console.log(list(1, list(2, 3).length, twice(twice(1))));
    ";
    assert_eq!(run(src), "[1, 2, 4]\n");
}

#[test]
fn separators_and_one_or_more() {
    let src = "
        macro sum { { ($x:expr $(, $y:expr)*) } => { $x $(+ $y)* } }
        macro all { { ($($c:expr);+) } => { true $(&& $c)+ } }
        console.log(sum(1), sum(1, 2, 3), all(1 < 2; 2 < 3), all(1 < 2; 3 < 2));
    ";
    assert_eq!(run(src), "1 6 true false\n");
}

#[test]
fn literal_and_ident_fragments() {
    let src = "
        macro shout { ($s:literal) => { console.log($s + '！'); } }
        shout 'ぴよ';
        shout 42;
    ";
    let (code, _) = error(&format!("{} macro m {{ ($x:ident) => {{ $x }} }} m 1;", ""));
    assert_eq!(code, Code::Syntax);
    assert_eq!(run(&src.replace("shout 42;", "")), "ぴよ！\n");
}

#[test]
fn no_matching_rule_is_a_syntax_error() {
    let (code, msg) = error("macro m { (yes) => { 1 } } m no;");
    assert_eq!(code, Code::Syntax);
    assert!(msg.contains("どの規則にも当てはまりません"), "{}", msg);
}

#[test]
fn errors_in_a_fragment_are_reported_as_they_are() {
    // 断片の中の `==` は「規則に当てはまらない」ではなく、constable の C0002 になる
    let (code, msg) = error("macro m { { ($e:expr) } => { $e } } m(1 == 1);");
    assert_eq!(code, Code::DoubleEquals, "{}", msg);
}

#[test]
fn runaway_recursion_stops() {
    let (code, msg) = error("macro forever { {} => { forever } } forever;");
    assert_eq!(code, Code::Syntax);
    assert!(msg.contains("展開が"), "{}", msg);
}

#[test]
fn definition_errors() {
    let (_, msg) = error("macro m { ($x:expr) => { $y } }");
    assert!(msg.contains("`$y` はパターンで捕まえていません"), "{}", msg);
    let (_, msg) = error("macro m { ($x) => { $x } }");
    assert!(msg.contains("種類が必要"), "{}", msg);
    let (_, msg) = error("macro m { ($x:thing) => { $x } }");
    assert!(msg.contains("知らない断片の種類"), "{}", msg);
    let (_, msg) = error("macro m { ($($x:expr),*) => { $x } } m 1;");
    assert!(msg.contains("繰り返し"), "{}", msg);
}

#[test]
fn macros_persist_across_repl_inputs() {
    let mut it = Interp::new("repl");
    eval_repl(&mut it, "macro twice { { ($e:expr) } => { $e + $e } }").unwrap();
    let v = eval_repl(&mut it, "twice(21)").unwrap().unwrap();
    assert_eq!(v.repr(), "42");
}

// ------------------------------------------------------------------ corpse

#[test]
fn class_needs_corpse() {
    let (code, _) = error("class Piyo {}");
    assert_eq!(code, Code::Class);
}

#[test]
fn corpse_class_expands_to_record_and_methods() {
    let src = "
        import corpse;
        record Bird { wings: Integer }
        class Piyo extends Bird {
          name: string;
          size: Integer;
          speak(self) { 'ぴよ！' + self.name }
          feed(self, food: string) { self.name + ' は ' + food + ' を食べた' }
        }
        let p = Piyo { wings: 2, name: 'ぴーちゃん', size: 1 };
        console.log(p.speak());
        console.log(p.feed('メロンパン'));
        console.log(p is Bird, p is Piyo { name, size: 1 });
        console.log(p.WHAT);
    ";
    assert_eq!(
        run(src),
        "ぴよ！ぴーちゃん\nぴーちゃん は メロンパン を食べた\ntrue true\nPiyo\n"
    );
}

#[test]
fn corpse_classes_are_records_and_generic_functions() {
    // class で書いたものも record で書いたものも同じように使える
    let src = "
        import corpse;
        class Wall { }
        class Piyo { name: string; }
        method collide(a: Piyo, b: Wall) { a.name + 'がぶつかった' }
        method collide :before (a: Piyo, b: _) { console.log('ぶつかる…'); }
        let p = Piyo.new('ぴよ');
        console.log(p.collide(Wall {}));
        let q = p with { name: 'ぴよぴよ' };
        console.log(q.name, p.name);
    ";
    assert_eq!(run(src), "ぶつかる…\nぴよがぶつかった\nぴよぴよ ぴよ\n");
}

#[test]
fn corpse_class_errors_point_at_the_user_code() {
    let src = "import corpse;\nclass Piyo {\n  speak(self) {\n    self.nope\n  }\n}\nPiyo {}.speak();";
    match run_capture(src) {
        Ok(_) => panic!("エラーを期待しました"),
        Err(d) => assert_eq!(d.line, 4, "{}", d.render_short("test.csp")),
    }
}
