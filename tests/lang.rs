//! 言語機能の結合テスト。console.log の出力を比べる。

use conspire::diag::Code;
use conspire::run_capture;

fn run(src: &str) -> String {
    match run_capture(src) {
        Ok(out) => out,
        Err(d) => panic!("失敗しました: {}", d.render_short("test.csp")),
    }
}

fn fails_with(src: &str, code: Code) {
    match run_capture(src) {
        Ok(out) => panic!("{:?} を期待しましたが成功しました: {}", code, out),
        Err(d) => assert_eq!(d.code, code, "{}", d.render_short("test.csp")),
    }
}

/// 静的検査を外して（`--unchecked` と同じ）、実行時のエラーを確かめる
fn runtime_error(src: &str) -> String {
    match conspire::run_capture_with(src, false) {
        Ok(out) => panic!("エラーを期待しましたが成功しました: {}", out),
        Err(d) => {
            assert_eq!(d.code, Code::Runtime, "{}", d.render_short("test.csp"));
            d.args[0].clone()
        }
    }
}

#[test]
fn if_is_an_expression() {
    assert_eq!(
        run("let x = if eq?(1, 1) { 'ぴよ！' } else { 'ぴよ…' }; console.log(x);"),
        "ぴよ！\n"
    );
    assert_eq!(run("let x = if false { 1 }; console.log(x, void?(x));"), "void true\n");
    assert_eq!(
        run("console.log(if 1 > 2 { 'a' } else if 2 > 1 { 'b' } else { 'c' });"),
        "b\n"
    );
}

#[test]
fn blocks_return_last_expression() {
    assert_eq!(run("let x = { let a = 1; a + 1 }; console.log(x);"), "2\n");
    assert_eq!(run("let x = { 1; }; console.log(x);"), "void\n");
}

#[test]
fn numeric_tower() {
    assert_eq!(run("console.log(1 / 3 + 1 / 6);"), "1/2\n");
    assert_eq!(run("console.log(6 / 3, 1 / 3 * 3);"), "2 1\n");
    assert_eq!(run("console.log(expt(2, 100));"), "1267650600228229401496703205376\n");
    assert_eq!(run("console.log(0.5 + 1 / 2, 1 / 4 + 0.25);"), "1.0 0.5\n");
    assert_eq!(
        run("console.log((1 / 3).WHAT, 3.WHAT, 1.5.WHAT);"),
        "Rational Integer Float\n"
    );
    assert_eq!(
        run("console.log(expt(2, -2), sqrt(16), numerator(6 / 4), denominator(6 / 4));"),
        "1/4 4 3 2\n"
    );
    assert!(runtime_error("1 / 0;").contains("0 で割りました"));
}

#[test]
fn predicates_and_equality() {
    assert_eq!(
        run("console.log(eq?('a', 'a'), eq?(1, 1.0), equal?([1, [2]], [1, [2]]), eq?([1], [1]));"),
        "true false true false\n"
    );
    assert_eq!(
        run("console.log(even?(4), odd?(4), empty?([]), empty?('x'), null?([]));"),
        "true false true false true\n"
    );
}

#[test]
fn strict_booleans() {
    fails_with("let count = 1; if count { 1 }", Code::NonBooleanCondition);
    fails_with("let s = 'x'; while s { 1 }", Code::NonBooleanCondition);
    fails_with("console.log(1 && true);", Code::NonBooleanCondition);
    fails_with("console.log(!0);", Code::NonBooleanCondition);
    assert_eq!(run("console.log(true && !false, false || true);"), "true true\n");
}

#[test]
fn js_habits_are_rejected() {
    fails_with("var x = 1;", Code::Var);
    fails_with("let a = 1 == 1;", Code::DoubleEquals);
    fails_with("let a = 1 === 1;", Code::DoubleEquals);
    fails_with("let a = 1 != 2;", Code::NotEquals);
    fails_with("let p = new Piyo();", Code::NewOperator);
    fails_with("let a = true ? 1 : 2;", Code::Ternary);
    fails_with("let t = typeof x;", Code::TypeofInstanceof);
    fails_with("let n = null;", Code::NullUndefined);
    fails_with("let n = undefined;", Code::NullUndefined);
    fails_with("let s = this;", Code::This);
    fails_with("let a = x ?? 1;", Code::NullishCoalescing);
    fails_with("class Piyo {}", Code::Class);
}

#[test]
fn let_shadowing_and_let_bang() {
    assert_eq!(
        run("let input = ' 42 '; let input = input.trim(); let input = Integer.parse(input); console.log(input + 1);"),
        "43\n"
    );
    assert_eq!(
        run("let! total = 0; for x in [1, 2, 3] { total = total + x; } console.log(total);"),
        "6\n"
    );
    assert_eq!(run("let! i = 0; while i < 5 { i = i + 1; } console.log(i);"), "5\n");
    fails_with("let n = 0; n = 1;", Code::LetReassign);
    assert!(runtime_error("let h: String | void = 1;").contains("String | void"));
    assert_eq!(
        run("let h: String | void = if false { 'x' }; console.log(h);"),
        "void\n"
    );
}

#[test]
fn identifiers_with_question_and_bang() {
    assert_eq!(
        run("function big?(n) { n > 10 } console.log(big?(11), !big?(1));"),
        "true true\n"
    );
    assert_eq!(
        run("let! done = false; function finish!() { done = true; } finish!(); console.log(done);"),
        "true\n"
    );
}

#[test]
fn records_accessors_and_with() {
    let src = "
        record Piyo { name: String, size: Integer }
        let p = Piyo { name: 'ぴよ', size: 1 };
        let q = p with { name: 'ぴよぴよ' };
        console.log(p.name, q.name, q.size, name(q));
        console.log(p);
        console.log(equal?(p, Piyo { size: 1, name: 'ぴよ' }), eq?(p, q));
    ";
    assert_eq!(
        run(src),
        "ぴよ ぴよぴよ 1 ぴよぴよ\nPiyo { name: 'ぴよ', size: 1 }\ntrue false\n"
    );
    fails_with(
        "record P { a: Integer } let p = P { a: 1 }; p.a = 2;",
        Code::ImmutableRecord,
    );
    assert!(runtime_error("record P { a: Integer } let p = P { };").contains("`a` がありません"));
    assert!(runtime_error("record P { a: Integer } let p = P { a: 1, b: 2 };").contains("`b` はありません"));
}

#[test]
fn uniform_access_lets_methods_replace_fields() {
    let src = "
        record Order { price: Integer, count: Integer }
        method total(o: Order) { o.price * o.count }
        let o = Order { price: 120, count: 3 };
        console.log(o.total, o.total(), total(o));
    ";
    assert_eq!(run(src), "360 360 360\n");
}

#[test]
fn new_is_a_generic_function() {
    let src = "
        record Piyo { name: String, size: Integer }
        console.log(Piyo.new('a', 2));
        method new(t: Type[Piyo], name: String) { Piyo { name: name, size: 1 } }
        console.log(Piyo.new('ぴよ'), new(Piyo, 'ぴ'));
    ";
    assert_eq!(
        run(src),
        "Piyo { name: 'a', size: 2 }\nPiyo { name: 'ぴよ', size: 1 } Piyo { name: 'ぴ', size: 1 }\n"
    );
}

#[test]
fn multiple_dispatch_picks_most_specific() {
    let src = "
        record Bird { name: String }
        record Piyo : Bird { size: Integer }
        record Wall { }
        generic collide(a, b);
        method collide(a: Bird, b: Wall) { 'ごつん' }
        method collide(a: Piyo, b: Wall) { 'ぴよっ' }
        method collide(a: _, b: _) { '…' }
        let p = Piyo { name: 'ぴよ', size: 1 };
        let w = Wall { };
        console.log(p.collide(w), collide(Bird { name: 'b' }, w), collide(w, p));
        console.log(p.name, p is Bird, p is Piyo, Bird { name: 'x' } is Piyo);
    ";
    assert_eq!(run(src), "ぴよっ ごつん …\nぴよ true true false\n");
}

#[test]
fn dispatch_on_builtin_types() {
    let src = "
        method describe(x: Integer) { 'integer' }
        method describe(x: Rational) { 'rational' }
        method describe(x: Number) { 'number' }
        method describe(x: String) { 'string' }
        method describe(x: void) { 'void' }
        console.log(describe(1), describe(1 / 2), describe(0.5), describe('s'), describe(void));
    ";
    assert_eq!(run(src), "integer rational number string void\n");
    assert!(runtime_error("method f(x: Integer) { x } f('a');").contains("`f(String)`"));
}

#[test]
fn ambiguous_dispatch_is_an_error() {
    let src = "
        record A { } record B { }
        method m(x: A, y: _) { 1 }
        method m(x: _, y: B) { 2 }
        m(A { }, B { });
    ";
    assert!(runtime_error(src).contains("選べません"));
}

#[test]
fn functions_cannot_be_extended() {
    assert!(runtime_error("function f(x) { x } method f(x: Integer) { x }").contains("function"));
    assert!(runtime_error("function double(x: Integer) { x * 2 } double('a');").contains("Integer"));
}

#[test]
fn method_combination() {
    let src = "
        record Piyo { name: String }
        method speak(p: Piyo) { console.log('primary'); 'ぴよ' }
        method speak :before (p: Piyo) { console.log('before'); }
        method speak :after (p: Piyo) { console.log('after'); }
        method speak :around (p: Piyo) {
            console.log('around in');
            let r = callNextMethod();
            console.log('around out');
            r + '！'
        }
        console.log(Piyo { name: 'p' }.speak());
    ";
    assert_eq!(run(src), "around in\nbefore\nprimary\nafter\naround out\nぴよ！\n");
}

#[test]
fn call_next_method_walks_up() {
    let src = "
        record Bird { name: String }
        record Piyo : Bird { }
        method speak(b: Bird) { 'ちゅん' }
        method speak(p: Piyo) { 'ぴよ/' + callNextMethod() }
        console.log(Piyo { name: 'p' }.speak());
    ";
    assert_eq!(run(src), "ぴよ/ちゅん\n");
}

#[test]
fn pattern_matching_with_is() {
    let src = "
        record Piyo { name: String, size: Integer }
        let p = Piyo { name: 'ぴよ', size: 3 };
        if p is Piyo { name, size: s } { console.log(name, s); }
        if p is Piyo q { console.log(q.size); }
        if p is Piyo { console.log('piyo'); }
        let h = if false { 'x' };
        if h is void { console.log('なかった'); } else { console.log(h.length); }
        let h2 = if true { 'xyz' };
        if h2 is String s { console.log(s.length); }
        if [1, 2, 3] is [a, ...rest] { console.log(a, rest); }
        if [1, 2] is [a, b, c] { console.log('no'); } else { console.log('len'); }
        if p is Piyo { size: 3 } && p.name.length > 1 { console.log('both'); }
        console.log(p is Piyo { size: 4 });
    ";
    assert_eq!(run(src), "ぴよ 3\n3\npiyo\nなかった\n3\n1 [2, 3]\nlen\nboth\nfalse\n");
}

#[test]
fn or_else_replaces_logical_or() {
    assert_eq!(
        run("let n = if false { 'x' }; console.log(n.orElse('ななし'), 'あ'.orElse('ななし'));"),
        "ななし あ\n"
    );
}

#[test]
fn tail_calls_do_not_grow_the_stack() {
    assert_eq!(
        run(
            "function loop(n, acc) { if zero?(n) { acc } else { loop(n - 1, acc + 1) } } console.log(loop(300000, 0));"
        ),
        "300000\n"
    );
    // 総称関数どうしの相互再帰も末尾呼び出し
    let src = "
        method ev?(n: Integer) { if zero?(n) { true } else { od?(n - 1) } }
        method od?(n: Integer) { if zero?(n) { false } else { ev?(n - 1) } }
        console.log(ev?(200001));
    ";
    assert_eq!(run(src), "false\n");
}

#[test]
fn lambdas_and_higher_order() {
    assert_eq!(
        run("console.log([1, 2, 3].map(x => x * 2), [1, 2, 3, 4].filter((x) => even?(x)));"),
        "[2, 4, 6] [2, 4]\n"
    );
    assert_eq!(
        run("console.log([1, 2, 3].reduce(0, (a, x) => a + x), range(3), [3, 1, 2].sort());"),
        "6 [0, 1, 2] [1, 2, 3]\n"
    );
    assert_eq!(
        run("let add = function (a, b) { a + b }; console.log(add(1, 2));"),
        "3\n"
    );
    assert_eq!(
        run("function adder(n) { x => x + n } let add3 = adder(3); console.log(add3(4));"),
        "7\n"
    );
}

#[test]
fn strings() {
    assert_eq!(
        run("console.log('ぴよ: ' + 'ぴよ', 'abc'.length, 'a,b'.split(','), ['a', 'b'].join('-'));"),
        "ぴよ: ぴよ 3 ['a', 'b'] a-b\n"
    );
    assert_eq!(run("console.log(1.toString() + '個');"), "1個\n");
    assert!(runtime_error("'a' + 1;").contains("toString"));
}

#[test]
fn interrogate_vocabulary() {
    let src = "
        record Piyo { name: String }
        method speak(p: Piyo) { 'ぴよ' }
        console.log(Piyo { name: 'a' }.WHAT, 1.WHAT, speak.WHERE, Piyo.WHERE);
        console.log(speak.HOW);
    ";
    assert_eq!(
        run(src),
        "Piyo Integer test.csp:3 test.csp:2\n['speak(Piyo)  @ test.csp:3']\n"
    );
}

#[test]
fn const_is_an_alias_of_let() {
    assert_eq!(
        run("const label = if eq?(1, 1) { 'ぴよ！' } else { 'ぴよ…' }; console.log(label);"),
        "ぴよ！\n"
    );
}

// ---- PR #2 のレビューで見つかった回帰

#[test]
fn member_access_skips_non_callable_variables() {
    let src = "
        record P { name: String }
        let p = P { name: 'a' };
        let name = p.name;
        console.log(p.name, name);
    ";
    assert_eq!(run(src), "a a\n");
}

#[test]
fn generic_declaration_reuses_builtin_generic() {
    assert_eq!(
        run("generic length(x); console.log([1, 2].length, 'abc'.length);"),
        "2 3\n"
    );
}

#[test]
fn ambiguity_is_checked_against_all_applicable_methods() {
    let src = "
        record X1 {} record X2 : X1 {} record X3 : X2 {} record X4 : X3 {}
        record Y1 {} record Y2 : Y1 {}
        method f(a: X4, b: Y1) { 'a' }
        method f(a: X3, b: Y1) { 'b' }
        method f(a: X1, b: Y2) { 'c' }
        f(X4 {}, Y2 {});
    ";
    assert!(runtime_error(src).contains("選べません"));
}

#[test]
fn setter_name_handles_non_ascii_members() {
    assert!(runtime_error("let x = 1; x.名前 = 2;").contains("set名前!"));
}

#[test]
fn huge_rationals_convert_to_float() {
    assert_eq!(
        run("let n = expt(10, 400); console.log(toFloat((n + 1) / n));"),
        "1.0\n"
    );
}

#[test]
fn variables_and_functions_live_in_separate_namespaces() {
    // 同じ名前の変数と総称関数は共存する
    assert_eq!(run("let x = 5; method x(a: _) { a } console.log(x, 7.x());"), "5 7\n");
    assert_eq!(run("let size = 3; generic size(a); console.log(size);"), "3\n");
    // `let length = xs.length;` で組み込みの length は壊れない
    assert_eq!(
        run("let xs = [1, 2]; let length = xs.length; console.log(length, xs.length, 'abc'.length);"),
        "2 2 3\n"
    );
    // 裸の名前は変数が先
    assert!(runtime_error("let length = 2; length([1]);").contains("呼び出せません"));
    // 関数を値として渡すのはそのまま
    assert_eq!(
        run("console.log([1, 2, 3, 4].filter(even?), [1, 2].map(toString));"),
        "[2, 4] ['1', '2']\n"
    );
}

#[test]
fn dot_calls_only_see_declared_functions() {
    let msg = runtime_error("let twice = x => x * 2; 3.twice();");
    assert!(msg.contains("変数です"), "{}", msg);
    assert_eq!(run("let twice = x => x * 2; console.log(twice(3));"), "6\n");
    assert_eq!(run("function twice(x) { x * 2 } console.log(3.twice());"), "6\n");
}

#[test]
fn functions_cannot_be_assigned() {
    assert!(runtime_error("function f() { 1 } f = 2;").contains("関数なので代入できません"));
}

#[test]
fn function_cannot_replace_a_generic() {
    assert!(runtime_error("generic g(a); function g(a) { a }").contains("総称関数"));
}

#[test]
fn generic_declaration_does_not_replace_a_function() {
    assert!(runtime_error("function f(a) { 'kept' } generic f(a);").contains("function"));
}

#[test]
fn methods_can_be_added_to_an_accessor_hidden_by_a_variable() {
    let src = "
        record P { name: String }
        record Q { label: String }
        let p = P { name: 'a' };
        let name = p.name;
        method name(q: Q) { q.label }
        console.log(name, p.name, Q { label: 'b' }.name);
    ";
    assert_eq!(run(src), "a a b\n");
}

#[test]
fn lowercase_type_aliases() {
    // 正式名は String / Integer / Boolean / Float。小文字の4つは別名として書ける
    let src = "
        method kind(x: string) { 'S' }
        method kind(x: integer) { 'I' }
        method kind(x: boolean) { 'B' }
        method kind(x: float) { 'F' }
        let s: string | void = 'a';
        console.log(kind('a'), kind(1), kind(true), kind(0.5), s is string, 1 is integer, 0.5 is float);
        console.log('a'.WHAT, 1.WHAT, true.WHAT, 0.5.WHAT, string, integer, boolean, float);
    ";
    assert_eq!(
        run(src),
        "S I B F true true true\nString Integer Boolean Float String Integer Boolean Float\n"
    );
    // 別名で書いても、エラー表示は正式名
    let e = runtime_error("let h: string | void = 1;");
    assert!(e.contains("String | void"), "{e}");
    let e = runtime_error("method f(x: integer) { x } f('a');");
    assert!(e.contains("`f(String)`"), "{e}");
    // 小文字の別名はこの4つだけ
    assert!(runtime_error("let n: number = 1;").contains("number"));
}

#[test]
fn builtin_type_names_are_reserved_for_types() {
    // 正式名も小文字の別名も、レコード名（corpse の class も）には使えない
    for name in ["String", "Integer", "Boolean", "Float", "string", "integer", "boolean", "float"] {
        fails_with(&format!("record {name} {{ a: Integer }}"), Code::Syntax);
        fails_with(&format!("import corpse;\nclass {name} {{ a: Integer; }}"), Code::Syntax);
    }
    // ほかの組み込みの型は今まで通り
    assert_eq!(run("record Piyo { a: Integer } console.log(Piyo { a: 1 }.a);"), "1\n");
}

#[test]
fn variables_may_share_a_reserved_type_name() {
    // 変数名には使える。値の位置では変数、型の位置では組み込みの型として読む
    let src = "
        let String = 1;
        let string = 2;
        let x: String = 'a';
        let y: string | void = 'b';
        function f(s: String) { s }
        method g(s: string) { 'G' }
        console.log(String, string, x, y, f('c'), g('d'), 'e' is String, 'e' is string);
    ";
    assert_eq!(run(src), "1 2 a b c G true true\n");
    // 内側のスコープで同名の変数を作っても、注釈は組み込みの型のまま
    let src = "
        function h() { let Integer = 'not a type'; let n: Integer = 3; n }
        console.log(h());
    ";
    assert_eq!(run(src), "3\n");
    let e = runtime_error("let Boolean = 1; function k() { let b: Boolean = 'x'; b } k();");
    assert!(e.contains("Boolean"), "{e}");
}

#[test]
fn unknown_type_suggests_case_variant() {
    // 小文字の別名は4つだけ。`number` は無いので、大文字・小文字だけ違う型を候補に出す
    let e = runtime_error("let n: number = 1;");
    assert!(e.contains("`number` という型はありません。`Number` を意図していましたか？"), "{e}");
    let e = runtime_error("if 1 is number { 1 }");
    assert!(e.contains("`Number` を意図していましたか？"), "{e}");
    let e = runtime_error("record Piyo { a: Integer }\nlet p: piyo = 1;");
    assert!(e.contains("`Piyo` を意図していましたか？"), "{e}");
    // 綴りが違うものは候補を出さない
    let e = runtime_error("let n: Str = 1;");
    assert!(e.contains("`Str` という型はありません") && !e.contains("意図"), "{e}");
}

#[test]
fn call_next_method_validates_replaced_args() {
    // 組み込みメソッドに対して型の合わない引数を渡してもパニックせず実行時エラー
    let e = runtime_error("method length :around (s: String) { callNextMethod(123) } 'abc'.length;");
    assert!(e.contains("callNextMethod"), "{e}");

    // レコードのアクセサに対して型の合わない引数を渡してもパニックしない
    let e = runtime_error(
        "record Bird { name: String }
         record Piyo : Bird { size: Integer }
         method name(p: Piyo) { callNextMethod(123) }
         Piyo { name: 'a', size: 1 }.name;",
    );
    assert!(e.contains("callNextMethod"), "{e}");

    // ユーザー定義の次のメソッドの型条件も守る
    let e = runtime_error(
        "method f(x: Number) { x + 1 }
         method f(x: Integer) { callNextMethod('oops') }
         f(1);",
    );
    assert!(e.contains("callNextMethod"), "{e}");

    // 引数の個数が合わない場合も実行時エラー
    let e = runtime_error("method length :around (s: String) { callNextMethod('a', 'b') } 'abc'.length;");
    assert!(e.contains("callNextMethod"), "{e}");

    // `:before` の副作用が走る前に引数の型を確かめる
    let src = "
        let! ran = false;
        method g :around (x: Integer) { callNextMethod('bad') }
        method g :before (x: Any) { ran = true; }
        method g(x: Integer) { x }
        g(1);
    ";
    let mut it = conspire::Interp::new("test.csp");
    it.static_check = false;
    assert!(conspire::run_source(&mut it, src).is_err());
    assert_eq!(it.globals.lookup_var("ran").unwrap().repr(), "false");

    // 型の合う差し替えは引き続き動く
    assert_eq!(
        run("method length :around (s: String) { callNextMethod('hello') } console.log('a'.length);"),
        "5\n"
    );
}

#[test]
fn range_rejects_huge_bigint_span() {
    assert!(runtime_error("range(0, expt(10, 30));").contains("大きすぎます"));
    assert_eq!(run("console.log(range(10, 5));"), "[]\n");
}

#[test]
fn positive_and_negative_on_tiny_rationals() {
    let src = "
        let eps = 1 / expt(10, 400);
        console.log(positive?(eps), negative?(eps), positive?(-eps), negative?(-eps));
        console.log(positive?(0), negative?(0), positive?(0.0), negative?(-0.0));
    ";
    assert_eq!(run(src), "true false false true\nfalse false false false\n");
}

#[test]
fn constable_render_handles_zero_col_with_hint() {
    let d = conspire::diag::Diagnostic::new(Code::LetReassign, 1, 0, 1).arg("x");
    let rendered = d.render_constable("test.csp", "x = 1;");
    assert!(rendered.contains("ヒント:"), "{rendered}");
}

#[test]
fn void_and_any_specs_are_canonical() {
    let src = "
        method f(x: Void) { 'A' }
        method f(x: void) { 'B' }
        method g(x: Any) { 'X' }
        method g(x: _) { 'Y' }
        console.log(f(void), f.HOW.length, g(1), g.HOW.length);
    ";
    assert_eq!(run(src), "B 1 Y 1\n");
}

#[test]
fn duplicate_fields_in_record_lit_and_with_are_rejected() {
    fails_with("record P { a: Integer }\nP { a: 1, a: 2 };", Code::Syntax);
    fails_with("record P { a: Integer }\nlet p = P { a: 1 };\np with { a: 2, a: 3 };", Code::Syntax);
}

#[test]
fn let_not_equals_is_not_let_bang() {
    fails_with("let!=1;", Code::NotEquals);
}

// ---------------------------------------------------------------- return（2026-12-14）

#[test]
fn return_leaves_the_innermost_function() {
    // for の中からでも関数ごと抜ける
    assert_eq!(
        run("function f(xs) { for x in xs { if x > 2 { return x; } } 0 - 1 } console.log(f([1, 2, 3, 4]), f([1]));"),
        "3 -1\n"
    );
    // ラムダの return はラムダから抜ける（map は続く）
    assert_eq!(
        run("console.log([1, 2, 3].map(x => { if x > 1 { return 0; } x }));"),
        "[1, 0, 0]\n"
    );
    // メソッド、:around、:before
    assert_eq!(
        run("generic g(x);
            method g(x: Integer) { return x + 1; }
            method g :around (x: Integer) { let r = callNextMethod(); return r * 10; }
            method g :before (x: Integer) { if x > 0 { return 5; } console.log('b'); }
            console.log(g(1), g(0));"),
        "b\n20 10\n"
    );
}

#[test]
fn return_keeps_tail_calls() {
    assert_eq!(
        run("function f(n) { if zero?(n) { return 'done'; } return f(n - 1); } console.log(f(1000000));"),
        "done\n"
    );
}
