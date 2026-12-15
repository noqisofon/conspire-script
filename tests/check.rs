//! 実行前の静的検査のテスト。
//!
//! 誤検出（正しいプログラムを止めてしまう）を見つけたら、ここに「通るべきプログラム」として足してから直す。

use conspire::diag::Code;
use conspire::{Interp, eval_repl, run_capture, run_capture_with};

fn run(src: &str) -> String {
    match run_capture(src) {
        Ok(out) => out,
        Err(d) => panic!("失敗しました: {}", d.render_short("test.csp")),
    }
}

/// 静的検査で止まること。実行前に止まるので、console.log の出力は出ない
fn rejects(src: &str, code: Code) -> String {
    match run_capture(src) {
        Ok(out) => panic!("{:?} を期待しましたが成功しました: {}", code, out),
        Err(d) => {
            assert_eq!(d.code, code, "{}", d.render_short("test.csp"));
            d.render_short("test.csp")
        }
    }
}

/// 静的検査は通り、実行時のエラーで止まること
fn runtime_error(src: &str) -> String {
    match run_capture(src) {
        Ok(out) => panic!("エラーを期待しましたが成功しました: {}", out),
        Err(d) => {
            assert_eq!(d.code, Code::Runtime, "{}", d.render_short("test.csp"));
            d.args[0].clone()
        }
    }
}

const MAYBE: &str = "let a = 1; let hoge: String | void = if eq?(a, 2) { 'ほげ' };\n";

// ---------------------------------------------------------------- void かもしれない

#[test]
fn member_call_on_maybe_void_is_rejected() {
    let msg = rejects(&format!("{}console.log(hoge.length);", MAYBE), Code::MaybeVoid);
    assert!(msg.contains("`hoge` may be void"), "{}", msg);
    assert!(msg.contains("test.csp:2:13"), "{}", msg);
    // 注釈がなくても、else のない if から T | void が付く
    rejects("let a = 1; let h = if eq?(a, 2) { 'x' }; h.length;", Code::MaybeVoid);
    // 裸の呼び出しも同じ
    rejects(&format!("{}length(hoge);", MAYBE), Code::MaybeVoid);
    // 必ず void の値も
    rejects("let h = void; h.length;", Code::MaybeVoid);
}

#[test]
fn rejected_before_anything_runs() {
    // 静的検査は実行前なので、前の行の出力も出ない
    let src = format!("console.log('前');\n{}console.log(hoge.length);", MAYBE);
    let mut it = Interp::new("test.csp");
    it.captured = Some(String::new());
    assert!(conspire::run_source(&mut it, &src).is_err());
    assert_eq!(it.captured.as_deref(), Some(""));
}

#[test]
fn operators_on_maybe_void_are_rejected() {
    rejects("let a = 1; let n = if eq?(a, 2) { 1 }; n + 1;", Code::MaybeVoid);
    rejects("let a = 1; let n = if eq?(a, 2) { 1 }; n < 3;", Code::MaybeVoid);
    rejects(
        "let a = 1; let xs = if eq?(a, 2) { [1] }; for x in xs { x; }",
        Code::MaybeVoid,
    );
}

#[test]
fn accessor_returns_field_type() {
    let src = "record P { name: String | void }\nlet p = P { name: void };\np.name.length;";
    rejects(src, Code::MaybeVoid);
    // void でないフィールドは通る
    assert_eq!(
        run("record P { name: String } let p = P { name: 'ぴよ' }; console.log(p.name.length);"),
        "2\n"
    );
}

// ---------------------------------------------------------------- is による絞り込み

#[test]
fn is_narrows_in_both_branches() {
    let src = format!(
        "{}
        if hoge is void {{ console.log('なし'); }} else {{ console.log(hoge.length); }}
        if hoge is String s {{ console.log(s.length); }}
        if hoge is String {{ console.log(hoge.length); }}
        if !(hoge is void) {{ console.log(hoge.length); }}
        if void?(hoge) {{ console.log('なし'); }} else {{ console.log(hoge.length); }}
        if hoge is String && hoge.length > 0 {{ console.log('ある'); }}
        if hoge is void || hoge.length > 0 {{ console.log('どちらか'); }}
        console.log(hoge.orElse('既定').length);
        let n = if hoge is void {{ 0 }} else {{ hoge.length }};
        console.log(n + 1);",
        MAYBE
    );
    assert_eq!(run(&src), "なし\nなし\nどちらか\n2\n1\n");
}

#[test]
fn narrowing_stays_inside_the_branch() {
    rejects(
        &format!("{}if hoge is void {{ 0 }} else {{ 1 }}; hoge.length;", MAYBE),
        Code::MaybeVoid,
    );
    // then 側では void
    rejects(&format!("{}if hoge is void {{ hoge.length }};", MAYBE), Code::MaybeVoid);
}

#[test]
fn record_patterns_bind_field_types() {
    let src = "record P { name: String | void }
        let p = P { name: 'ぴよ' };
        if p is P { name: n } { n.length; }";
    rejects(src, Code::MaybeVoid);
    let ok = "record P { name: String | void }
        let p = P { name: 'ぴよ' };
        if p is P { name: n } && n is String s { console.log(s.length); }";
    assert_eq!(run(ok), "2\n");
}

// ---------------------------------------------------------------- 型注釈と呼び出し

#[test]
fn let_annotation_mismatch() {
    let msg = rejects("let x: String = 1;", Code::TypeMismatch);
    assert!(msg.contains("`x` should be String, but it is Integer"), "{}", msg);
    rejects("let a = 1; let x: String = if eq?(a, 1) { 'a' };", Code::MaybeVoid);
    rejects("let x: Integer = 1.5;", Code::TypeMismatch);
    // 数値塔：Integer は Number として通る
    assert_eq!(run("let x: Number = 1; console.log(x);"), "1\n");
}

#[test]
fn function_arguments_and_arity() {
    let msg = rejects("function double(x: Integer) { x * 2 } double('a');", Code::TypeMismatch);
    assert!(msg.contains("`x` should be Integer, but it is String"), "{}", msg);
    rejects("function double(x: Integer) { x * 2 } double(1, 2);", Code::Arity);
    // 型の分からない値は通す
    assert_eq!(
        run("function double(x: Integer) { x * 2 } function f(y) { double(y) } console.log(f(2));"),
        "4\n"
    );
}

#[test]
fn no_method_for_known_types() {
    let msg = rejects("method f(x: Integer) { x } f('a');", Code::NoMethod);
    assert!(msg.contains("`f(String)`"), "{}", msg);
    rejects("3.length;", Code::NoMethod);
    rejects(
        "record A { x: Integer } record B { y: Integer } let b = B { y: 1 }; b.x;",
        Code::NoMethod,
    );
    // union の候補のどれかでも受け取れなければ止める
    rejects(
        "let a = 1; let v: Integer | String = if eq?(a, 1) { 1 } else { 'a' }; v.length;",
        Code::NoMethod,
    );
}

#[test]
fn subtypes_may_be_more_specific_at_runtime() {
    // 静的には Bird でも、実行時は Piyo かもしれないので止めない
    let src = "record Bird { name: String }
        record Piyo : Bird { size: Integer }
        let b: Bird = Piyo { name: 'ぴよ', size: 1 };
        console.log(b.size);";
    assert_eq!(run(src), "1\n");
}

#[test]
fn user_methods_can_accept_void() {
    let src = format!(
        "{}method describe(x: void) {{ 'なし' }}
        method describe(x: String) {{ x }}
        console.log(describe(hoge));",
        MAYBE
    );
    assert_eq!(run(&src), "なし\n");
}

#[test]
fn conditions_must_be_boolean() {
    rejects("if 1 { 2 }", Code::NonBooleanCondition);
    rejects("while 'a' { 1; }", Code::NonBooleanCondition);
    rejects(
        "let a = 1; let b = if eq?(a, 1) { true }; if b { 1 }",
        Code::NonBooleanCondition,
    );
    rejects("!1;", Code::NonBooleanCondition);
}

#[test]
fn let_reassign_is_found_without_running() {
    // f は呼ばれないが、書いた時点で止める
    rejects("let n = 0; function f() { n = 1; }", Code::LetReassign);
    assert_eq!(run("let! n = 0; function f() { n = 1; } f(); console.log(n);"), "1\n");
}

// ---------------------------------------------------------------- 分からない所は黙る

#[test]
fn unknown_types_are_left_to_runtime() {
    // 注釈のない引数
    assert_eq!(run("function f(x) { x.length } console.log(f('abc'));"), "3\n");
    // let! は型を付けない
    assert_eq!(run("let! h = void; h = 'ab'; console.log(h.length);"), "2\n");
    // 組み込み関数の戻り値
    assert_eq!(run("let xs = [1, 2]; console.log(xs.length + 1);"), "3\n");
    // ラムダの呼び出し
    assert_eq!(run("let f = x => x + 1; console.log(f(1));"), "2\n");
    // 通らない枝は検査しても止めない
    assert_eq!(
        run("let xs = [1]; if xs is [] { console.log('空'); } else { console.log('ある'); }"),
        "ある\n"
    );
}

#[test]
fn type_values_and_new() {
    let src = "record Piyo { name: String }
        let p = Piyo.new('ぴよ');
        console.log(p.name);
        method new(t: Type[Piyo]) { Piyo { name: '名無し' } }
        console.log(Piyo.new().name);";
    assert_eq!(run(src), "ぴよ\n名無し\n");
}

#[test]
fn corpse_classes_and_macros_are_checked_after_expansion() {
    let src = "import corpse;
        class Piyo {
          name: String | void;
          speak(self) { 'ぴよ！' }
          nameLength(self) { self.name.length }
        }";
    // self には class の型が付くので、展開した後のメソッドの中で見つかる
    rejects(src, Code::MaybeVoid);
    let ok = "import corpse;
        class Piyo {
          name: String;
          speak(self) { 'ぴよ！' }
        }
        macro swap {
          { ($a:ident, $b:ident) } => { let tmp = $a; let $a = $b; let $b = tmp; }
        }
        let x = 'a'; let y = 'b';
        swap(x, y);
        console.log(Piyo { name: 'p' }.speak(), x, y);";
    assert_eq!(run(ok), "ぴよ！ b a\n");
}

// ---------------------------------------------------------------- 外し方

#[test]
fn unchecked_statement_leaves_it_to_runtime() {
    let msg = runtime_error(&format!(
        "{}@unchecked(\"実行時に確かめる\") let n = hoge.length;",
        MAYBE
    ));
    assert!(msg.contains("length(Void)"), "{}", msg);
}

#[test]
fn unchecked_function_and_block() {
    let f = format!(
        "{}@unchecked(\"呼ぶ前に確かめてある\")
        function f() {{ hoge.length }}
        @unchecked(\"ここもまとめて\") {{
          let x: String = 1;
        }}
        console.log('ok');",
        MAYBE
    );
    // 静的には通り、ブロックの中の注釈は実行時に止まる
    assert!(runtime_error(&f).contains("`x` は String のはず"));
    // 外の文には効かない
    rejects(
        &format!(
            "{}@unchecked(\"f だけ\") function f() {{ hoge.length }} hoge.length;",
            MAYBE
        ),
        Code::MaybeVoid,
    );
}

#[test]
fn unchecked_needs_a_reason_and_alibi_is_not_unchecked() {
    let e = run_capture("@unchecked let x = 1;").unwrap_err();
    assert_eq!(e.code, Code::Syntax);
    let e = run_capture("@unchecked() let x = 1;").unwrap_err();
    assert_eq!(e.code, Code::Syntax);
    // @alibi は profiler 向けの言い訳で、型検査は外さない
    rejects("@alibi(\"軽い\") let x: String = 1;", Code::TypeMismatch);
}

#[test]
fn underscore_annotation_forgets_the_type() {
    let msg = runtime_error(&format!("{}let h: _ = hoge; h.length;", MAYBE));
    assert!(msg.contains("length(Void)"), "{}", msg);
}

#[test]
fn whole_program_can_be_unchecked() {
    let src = format!("{}console.log(hoge.length);", MAYBE);
    let e = run_capture_with(&src, false).unwrap_err();
    assert_eq!(e.code, Code::Runtime);
}

#[test]
fn repl_uses_values_from_earlier_inputs() {
    let mut it = Interp::new("repl");
    eval_repl(&mut it, "let h = void;").unwrap();
    let e = eval_repl(&mut it, "h.length").err().expect("止まるはず");
    assert_eq!(e.code, Code::MaybeVoid);
    eval_repl(&mut it, "method describe(x: void) { 'なし' }").unwrap();
    assert!(eval_repl(&mut it, "describe(h)").is_ok());
    // let! のグローバルは型を付けない
    eval_repl(&mut it, "let! m = void;").unwrap();
    eval_repl(&mut it, "m = 'abc';").unwrap();
    assert!(eval_repl(&mut it, "m.length").is_ok());
}

#[test]
fn examples_pass_the_checker() {
    for f in ["examples/piyo.csp", "examples/macros.csp"] {
        let src = std::fs::read_to_string(f).unwrap();
        if let Err(d) = run_capture(&src) {
            panic!("{}: {}", f, d.render_short(f));
        }
    }
}

// ---------------------------------------------------------------- レビューで見つかったもの（PR 6）

#[test]
fn void_predicate_in_method_form_narrows() {
    let src = "let x: String | void = 'ab';
        if !x.void? { console.log(x.length); }
        if !x.void?() { console.log(x.length); }
        if x.void? { console.log('なし'); } else { console.log(x.length); }";
    assert_eq!(run(src), "2\n2\n2\n");
    // 利用者が void? にメソッドを足したら、組み込みの意味とは限らないので絞らない
    rejects(
        "record P { a: Integer }
        method void?(p: P) { true }
        let x: String | void = 'ab';
        if !x.void? { x.length; }",
        Code::MaybeVoid,
    );
}

#[test]
fn while_condition_narrows_the_body() {
    let src = "let x: String | void = 'ab';
        let! i = 0;
        while !(x is void) && i < 1 { console.log(x.length); i = i + 1; }";
    assert_eq!(run(src), "2\n");
    rejects(
        "let x: String | void = 'ab'; let! i = 0; while i < 1 { x.length; i = i + 1; }",
        Code::MaybeVoid,
    );
}

#[test]
fn unknown_then_branch_keeps_void() {
    // then 側の型が分からなくても、else のない if の void は残る
    let msg = rejects(
        "let c = false; let y = if c { 'a'.toString() }; console.log(y.length);",
        Code::MaybeVoid,
    );
    assert!(msg.contains("`y` may be void"), "{}", msg);
    rejects(
        "let c = false; let y = if c { 'a'.toString() }; let z: String = y;",
        Code::MaybeVoid,
    );
    rejects(
        "let c = false; let b = if c { true.WHAT }; if b { 1 }",
        Code::NonBooleanCondition,
    );
    // 絞り込めば通る
    assert_eq!(
        run("let c = true; let y = if c { 'a'.toString() }; if y is void { 0 } else { console.log(y.length); }"),
        "1\n"
    );
    // else があれば分からないまま
    assert_eq!(
        run("let c = true; let y = if c { 'ab'.toString() } else { 'c' }; console.log(y.length);"),
        "2\n"
    );
}

#[test]
fn nested_is_conditions_are_checked_in_linear_time() {
    let mut e = String::from("1");
    for _ in 0..24 {
        e = format!(
            "if (if true {{ {} }} else {{ 0 }}) is Integer n {{ n }} else {{ 0 }}",
            e
        );
    }
    let src = format!("console.log({});", e);
    // 入れ子が深いので、パーサーと評価器のために大きなスタックで動かす（CLI と同じ）
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            // 静的検査を外したときとの差だけを測る（2^24 回なら何十秒もかかる）
            let start = std::time::Instant::now();
            run_capture_with(&src, false).unwrap();
            let unchecked = start.elapsed();
            let start = std::time::Instant::now();
            assert_eq!(run(&src), "1\n");
            let checked = start.elapsed();
            assert!(
                checked < unchecked * 4 + std::time::Duration::from_millis(500),
                "{:?} vs {:?}",
                checked,
                unchecked
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn unknown_decorators_are_rejected() {
    let e = run_capture("@uncheked(\"理由\") let x = 1;").unwrap_err();
    assert_eq!(e.code, Code::Syntax);
    assert!(e.args[0].contains("@uncheked"), "{}", e.args[0]);
    assert_eq!(run("@alibi(\"軽い\") let x = 1; console.log(x);"), "1\n");
}

// ---------------------------------------------------------------- 未定義の名前

#[test]
fn undefined_names_are_rejected_with_a_suggestion() {
    let msg = rejects("let count = 1;\nconsole.log(cuont + 1);", Code::Undefined);
    assert!(msg.contains("`cuont` is not defined. Did you mean `count`?"), "{}", msg);
    assert!(msg.contains("test.csp:2:13"), "{}", msg);
    // 関数の呼び出し
    let msg = rejects("function double(x) { x * 2 }\ndoubel(3);", Code::Undefined);
    assert!(msg.contains("Did you mean `double`?"), "{}", msg);
    // `x.f` は関数だけを見る（変数に入れた関数は `.` で呼べない）
    rejects("'abc'.lenght;", Code::Undefined);
    rejects("let f = (x) => x; 1.f;", Code::Undefined);
    // 代入先
    rejects("let! n = 0; m = 1;", Code::Undefined);
    // 型の名前（注釈・is・親のレコード・フィールドの型）
    let msg = rejects("let s: Strng = 'a';", Code::Undefined);
    assert!(
        msg.contains("Did you mean `string`?") || msg.contains("Did you mean `String`?"),
        "{}",
        msg
    );
    rejects("let x = 1; if x is Intger { 1 };", Code::Undefined);
    rejects("record P : Q { a }", Code::Undefined);
    rejects("record P { a: Intger }", Code::Undefined);
    rejects("function f(x: Intger) { x }", Code::Undefined);
    // 候補が遠ければ「もしかして」は出さない
    let msg = rejects("zzzzzz;", Code::Undefined);
    assert!(!msg.contains("Did you mean"), "{}", msg);
}

#[test]
fn names_are_scoped_like_the_runtime() {
    // 別の関数の中の let は見えない
    rejects(
        "function f() { let secret = 1; secret }\nfunction g() { secret }",
        Code::Undefined,
    );
    // ブロックの中の let はブロックの外から見えない
    rejects(
        "let a = { let inner = 1; inner };\nconsole.log(inner);",
        Code::Undefined,
    );
    // `is` で束縛した名前は if の then だけ
    rejects("let x = 1; if x is Integer n { n } else { n };", Code::Undefined);
    rejects("let x = 1; let b = x is Integer n; n;", Code::Undefined);
}

#[test]
fn names_that_resolve_at_runtime_are_accepted() {
    // 後から let する名前を、中の関数から使う（呼ぶ時には定義されている）
    assert_eq!(
        run("function f() { later + 1 }\nlet later = 1;\nconsole.log(f());"),
        "2\n"
    );
    // ラムダの再帰
    assert_eq!(
        run("let fact = (n) => if n < 2 { 1 } else { n * fact(n - 1) };\nconsole.log(fact(5));"),
        "120\n"
    );
    // 後で定義する function・レコード・アクセサ
    assert_eq!(
        run("function f() { g(P { a: 1 }).a }\nfunction g(p) { p }\nrecord P { a }\nconsole.log(f());"),
        "1\n"
    );
    // `&&` の右辺では左辺の `is` で束縛した名前が見える
    assert_eq!(
        run("let x = 'ab'; if x is string s && s.length > 1 { console.log(s) };"),
        "ab\n"
    );
    // method の callNextMethod、for の変数、パターンのフィールド
    assert_eq!(
        run("record P { a }
             method show(p: P) { p.a }
             method show:around(p: P) { callNextMethod() + 1 }
             for i in [P { a: 1 }] { if i is P { a: v } { console.log(v, show(i)) } };"),
        "1 2\n"
    );
    // prelude と conspire.base の名前、console
    assert_eq!(run("console.log('a'.toUpperCase(), Integer.WHAT);"), "A Type\n");
}

#[test]
fn undefined_names_can_be_left_to_the_runtime() {
    assert!(
        runtime_error("@unchecked(\"実行時に確かめる\") console.log(nowhere);")
            .contains("`nowhere` は定義されていません")
    );
    assert!(run_capture_with("console.log(nowhere);", false).is_err());
}

#[test]
fn repl_sees_names_from_earlier_inputs() {
    let mut it = Interp::new("test.csp");
    eval_repl(&mut it, "let total = 1;").unwrap();
    eval_repl(&mut it, "function bump(x) { x + 1 }").unwrap();
    assert!(eval_repl(&mut it, "bump(total)").is_ok());
    let e = eval_repl(&mut it, "bump(totl)").err().expect("止まるはず");
    assert_eq!(e.code, Code::Undefined);
}

// ---------------------------------------------------------------- レコードリテラル

#[test]
fn record_literals_need_exactly_the_declared_fields() {
    let msg = rejects(
        "record P { name: string, size: Integer }\nP { name: 'a', szie: 1 };",
        Code::UnknownField,
    );
    assert!(msg.contains("`P` has no field `szie`. Did you mean `size`?"), "{}", msg);
    let msg = rejects(
        "record P { name: string, size: Integer }\nP { name: 'a' };",
        Code::MissingField,
    );
    assert!(msg.contains("`P` is missing field(s) `size`"), "{}", msg);
    // 親のフィールドも要る
    rejects("record A { a }\nrecord B : A { b }\nB { b: 1 };", Code::MissingField);
    // フィールドの型
    let msg = rejects(
        "record P { size: Integer }\nP { size: 'big' };",
        Code::FieldTypeMismatch,
    );
    assert!(msg.contains("`P.size` should be Integer, but it is String"), "{}", msg);
    rejects(
        &format!("{}record P {{ name: string }}\nP {{ name: hoge }};", MAYBE),
        Code::MaybeVoid,
    );
    // 型の分からない値は黙って通す
    assert_eq!(
        run("record P { size: Integer }\nfunction mk(x) { P { size: x } }\nconsole.log(mk(1).size);"),
        "1\n"
    );
    // 知らないレコード
    rejects("Pint { x: 1 };", Code::Undefined);
}

#[test]
fn imported_records_are_checked_too() {
    let dir = std::env::temp_dir().join(format!("conspire-check-{}-imported", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("bone.csp"),
        "export record Bone { name: string, ?size: Integer }",
    )
    .unwrap();
    let main = dir.join("main.csp");
    let main = main.to_str().unwrap();
    let ok = conspire::run_capture_in(main, "import 'bone';\nconsole.log(Bone { name: 'a' });").unwrap();
    assert_eq!(ok, "Bone { name: 'a', size: void }\n");
    let e = conspire::run_capture_in(main, "import 'bone';\nBone { size: 1 };").unwrap_err();
    assert_eq!(e.code, Code::MissingField);
    let e = conspire::run_capture_in(main, "import 'bone';\nBone { name: 1 };").unwrap_err();
    assert_eq!(e.code, Code::FieldTypeMismatch);
    // 別の関数の中の同じ名前のレコードは、ここから見えない（import したほうを使う）
    let ok = conspire::run_capture_in(
        main,
        "import 'bone';\nfunction f() { record Bone { id: Integer }; Bone { id: 1 } }\nconsole.log(Bone { name: 'a' }, f());",
    )
    .unwrap();
    assert_eq!(ok, "Bone { name: 'a', size: void } Bone { id: 1 }\n");
    // 外側に同じ名前が無ければ、関数の中にしかないレコードは外から使えない
    rejects(
        "function f() { record Zed { id: Integer }; Zed { id: 1 } }\nZed { nope: 1 };",
        Code::Undefined,
    );
    // 省略できるフィールドを読むときは void の確認が要る
    let e = conspire::run_capture_in(main, "import 'bone';\nlet b = Bone { name: 'a' };\nb.size + 1;").unwrap_err();
    assert_eq!(e.code, Code::MaybeVoid);
}

// ---------------------------------------------------------------- 省略できるフィールド

#[test]
fn optional_fields_default_to_void() {
    let src = "record Bird { name: string, ?wings: Integer }
               let a = Bird { name: 'ぴよ' };
               let b = Bird { name: 'はと', wings: 2 };
               console.log(a, b, Bird.new('から'));
               for x in [a, b] { if x.wings is Integer w { console.log(w + 1) } else { console.log('なし') } };";
    assert_eq!(
        run(src),
        "Bird { name: 'ぴよ', wings: void } Bird { name: 'はと', wings: 2 } Bird { name: 'から', wings: void }\nなし\n3\n"
    );
    // 型は `Integer | void`：確かめずに使うと止める
    rejects(
        "record Bird { name: string, ?wings: Integer }\nlet b = Bird { name: 'x' };\nb.wings + 1;",
        Code::MaybeVoid,
    );
    // void を明示してもよい。型が合わなければ止める
    assert_eq!(
        run("record B { ?w: Integer }\nconsole.log(B { w: void });"),
        "B { w: void }\n"
    );
    rejects("record B { ?w: Integer }\nB { w: 'x' };", Code::FieldTypeMismatch);
    // 親の省略できるフィールドは子でも省略できる
    assert_eq!(
        run("record A { ?a }\nrecord B : A { b }\nconsole.log(B { b: 1 });"),
        "B { a: void, b: 1 }\n"
    );
    // `?` の付かないフィールドは、実行時（--unchecked）でも省略できない
    assert!(run_capture_with("record B { a, ?b }\nB { b: 1 };", false).is_err());
    // new は後ろの省略できるフィールドだけ省ける
    assert!(run_capture_with("record B { ?a, b }\nB.new(1);", false).is_err());
}

#[test]
fn question_marks_elsewhere_are_still_ternaries() {
    for src in [
        "let a = true ? 1 : 2;",
        "let a = 1; let b = true ?a : 2;",
        "let b = ?a;",
    ] {
        let e = run_capture(src).unwrap_err();
        assert_eq!(e.code, Code::Ternary, "{}", src);
    }
}

#[test]
fn lowercase_alias_is_reported_by_its_proper_name() {
    let msg = rejects("let x: string = 1;", Code::TypeMismatch);
    assert!(msg.contains("String") && !msg.contains("string"), "{msg}");
    let msg = rejects("let x: integer | boolean = 'a';", Code::TypeMismatch);
    assert!(msg.contains("Integer") && msg.contains("Boolean"), "{msg}");
}

#[test]
fn shadowing_variable_does_not_change_reserved_type_annotation() {
    // 同名の変数があっても、静的検査は注釈を組み込みの型として読む
    let msg = rejects("let String = 1;\nlet x: String = 2;", Code::TypeMismatch);
    assert!(msg.contains("should be String, but it is Integer"), "{msg}");
    let msg = rejects(
        "let float = 'f';\nfunction f() { let y: float = 'a'; y }",
        Code::TypeMismatch,
    );
    assert!(msg.contains("should be Float, but it is String"), "{msg}");
    assert_eq!(
        run("let String = 1; let x: String = 'a'; console.log(x, String);"),
        "a 1\n"
    );
}

#[test]
fn removed_number_alias_suggests_number() {
    let msg = rejects("let n: number = 1;", Code::Undefined);
    assert!(msg.contains("`number` is not defined. Did you mean `Number`?"), "{msg}");
}

#[test]
fn short_names_get_no_guess() {
    let msg = rejects("record P : Q { a }", Code::Undefined);
    assert!(!msg.contains("Did you mean"), "{msg}");
    let msg = rejects("let x = 1; if x is Integer n { 1 }; n;", Code::Undefined);
    assert!(!msg.contains("Did you mean"), "{msg}");
}

#[test]
fn constable_explains_optional_and_field_types() {
    let e = run_capture("record Bird { name: String, ?wings: Integer }\nBird { wings: 1 };").unwrap_err();
    let s = e.render_constable("test.csp", "");
    assert!(s.contains("`?` 付きは省略すると void"), "{s}");
    let e = run_capture("record Bone { size: Integer }\nBone { size: 'big' };").unwrap_err();
    let s = e.render_constable("test.csp", "");
    assert!(s.contains("実行時には確かめていません"), "{s}");
}

#[test]
fn maybe_void_index_and_callee_are_rejected() {
    rejects("let i = 'abc'.indexOf('/'); 'abc'[i];", Code::MaybeVoid);
    rejects("let f = if false { x => x }; f(1);", Code::MaybeVoid);
    rejects("let f = void; f();", Code::MaybeVoid);
}

#[test]
fn imported_record_pattern_binds_field_types() {
    let dir = std::env::temp_dir().join(format!("conspire-check-pat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("bird.csp"),
        "export record Bird { name: String, ?wings: Integer }",
    )
    .unwrap();
    let main = dir.join("main.csp");
    let main = main.to_str().unwrap();

    // import したレコードの分解でも、省略できるフィールドの `| void` が伝わる
    let d = conspire::run_capture_in(
        main,
        "import 'bird';\nlet b = Bird { name: 'ぴよ' };\nif b is Bird { wings } { wings + 1 }",
    )
    .unwrap_err();
    assert_eq!(d.code, Code::MaybeVoid, "{}", d.render_short("main.csp"));

    let out = conspire::run_capture_in(
        main,
        "import 'bird';\nlet b = Bird { name: 'ぴよ', wings: 2 };\nif b is Bird { name, wings } { if wings is Integer w { console.log(name.length, w + 1); } }",
    )
    .unwrap();
    assert_eq!(out, "2 3\n");
}

#[test]
fn while_is_binds_in_condition_and_body() {
    let src = "
        let! x: Integer | void = 3;
        let! total = 0;
        while x is Integer n && n > 0 {
            total = total + n;
            x = if n > 1 { n - 1 };
        }
        console.log(total);
    ";
    assert_eq!(run(src), "6\n");

    let list_walk = "
        record Node { val: Integer, ?next: Node }
        let! cur: Node | void = Node { val: 1, next: Node { val: 2, next: Node { val: 3 } } };
        let! sum = 0;
        while cur is Node { val, next } {
            sum = sum + val;
            cur = next;
        }
        console.log(sum);
    ";
    assert_eq!(run(list_walk), "6\n");
}

#[test]
fn overridden_void_predicate_in_repl_stops_narrowing() {
    let mut it = Interp::new("repl");
    eval_repl(&mut it, "method void?(x: String) { true }").unwrap();
    let Err(e) = eval_repl(&mut it, "let x: String | void = 'ab'; if !void?(x) { x.length }") else {
        panic!("MaybeVoid を期待しました");
    };
    assert_eq!(e.code, Code::MaybeVoid, "{}", e.render_short("repl"));
}

#[test]
fn reassigning_repl_immutable_var_is_caught_statically() {
    let mut it = Interp::new("repl");
    it.captured = Some(String::new());
    eval_repl(&mut it, "let x = 1;").unwrap();
    let Err(e) = eval_repl(&mut it, "console.log('ran'); x = 2;") else {
        panic!("LetReassign を期待しました");
    };
    assert_eq!(e.code, Code::LetReassign, "{}", e.render_short("repl"));
    // 実行前に止まるので console.log は走らない
    assert_eq!(it.captured.as_deref(), Some(""));
}

// ---------------------------------------------------------------- 早期リターンと let! の絞り込み（2026-12-14）

#[test]
fn early_return_narrows_the_rest_of_the_block() {
    let src = "function f(s: String) {
          let i = s.indexOf('x');
          if i is void { return 0 - 1; }
          i + 1
        }
        console.log(f('ax'), f('b'));";
    assert_eq!(run(src), "2 -1\n");
    // 抜けない if の後ろでは絞らない
    rejects(
        "function f(s: String) { let i = s.indexOf('x'); if i is void { 0 } i + 1 }",
        Code::MaybeVoid,
    );
    // `return;` も抜ける（値は void）
    assert_eq!(
        run("function f(s: String) { let i = s.indexOf('x'); if i is void { return; } i + 1 } console.log(f('b'));"),
        "void\n"
    );
}

#[test]
fn early_return_with_or_and_else() {
    let src = "function f(s: String) {
          let a = s.indexOf('x');
          let b = s.indexOf('y');
          if a is void || b is void { return 0 - 1; }
          a + b
        }
        console.log(f('xy'), f('x'));";
    assert_eq!(run(src), "1 -1\n");
    // else の側で抜けると、後ろは then の型
    let src = "function f(s: String) {
          let i = s.indexOf('x');
          if i is Integer { console.log('ある'); } else { return 0; }
          i + 1
        }
        console.log(f('x'));";
    assert_eq!(run(src), "ある\n1\n");
    // if の値の中で抜ける
    let src = "function f(s: String) {
          let n = if s.indexOf('x') is Integer i { i } else { return 0; };
          n + 1
        }
        console.log(f('ax'), f('b'));";
    assert_eq!(run(src), "2 0\n");
}

#[test]
fn error_bang_does_not_come_back() {
    let src = format!("{MAYBE}if hoge is void {{ error!('なし') }}\nhoge.length;");
    assert_eq!(runtime_error(&src), "なし");
    // 利用者が error! を自分で書いたら、戻ってくるかもしれない
    rejects(
        "function error!(m) { console.log(m) }
        let a = 1; let hoge: String | void = if eq?(a, 2) { 'ほげ' };
        if hoge is void { error!('なし') }
        hoge.length;",
        Code::MaybeVoid,
    );
}

#[test]
fn return_outside_a_function_is_rejected() {
    rejects("return 1;", Code::ReturnOutside);
    rejects("let x = { return 1; };", Code::ReturnOutside);
    // --unchecked でも実行時に同じ番号で止まる
    let e = conspire::run_capture_with("console.log(1); return 1; console.log(2);", false).unwrap_err();
    assert_eq!(e.code, Code::ReturnOutside);
    // 関数・メソッド・ラムダの中なら書ける
    run("function f() { return 1; } method m(x: Integer) { return x; } let g = () => { return 1; }; f() + m(1) + g();");
}

#[test]
fn let_bang_is_typed_by_its_annotation_and_assignments() {
    rejects("let! s: String | void = void; s.length;", Code::MaybeVoid);
    rejects("let! s: String | void = 'a'; s = void; s.length;", Code::MaybeVoid);
    assert_eq!(
        run("let! s: String | void = void; s = 'abc'; console.log(s.length);"),
        "3\n"
    );
    // 注釈のない let! も、代入された値の型を追う
    rejects("let! s = 'abc'; s = void; s.length;", Code::MaybeVoid);
    assert_eq!(run("let! s = void; s = 'abc'; console.log(s.length);"), "3\n");
    // 注釈と合わない代入
    let msg = rejects("let! n: Integer = 0; n = 'a';", Code::TypeMismatch);
    assert!(msg.contains("`n` should be Integer, but it is String"), "{msg}");
}

#[test]
fn let_bang_assignment_is_checked_at_runtime() {
    let e = conspire::run_capture_with("let! n: Integer = 0; n = 'a';", false).unwrap_err();
    assert_eq!(e.code, Code::Runtime);
    assert!(
        e.args[0].contains("Integer のはずですが、String を代入しようとしました"),
        "{}",
        e.args[0]
    );
    assert_eq!(
        conspire::run_capture_with("let! n: Integer | void = 0; n = void; console.log(n);", false).unwrap(),
        "void\n"
    );
}

#[test]
fn let_bang_narrows_with_is() {
    let pre = "let! s: String | void = void;\n";
    assert_eq!(
        run(&format!(
            "{pre}if s is void {{ 0 }} else {{ s.length }}; console.log('ok');"
        )),
        "ok\n"
    );
    // 枝で代入しても、合わせた型で後ろへ進む
    assert_eq!(
        run(&format!("{pre}if s is void {{ s = 'x'; }}\nconsole.log(s.length);")),
        "1\n"
    );
    rejects(
        &format!("{pre}if s is void {{ s = 'x'; }} else {{ s = void; }}\ns.length;"),
        Code::MaybeVoid,
    );
    // while を抜けた後は条件が成り立たない
    assert_eq!(
        run(&format!("{pre}while s is void {{ s = 'yy'; }}\nconsole.log(s.length);")),
        "2\n"
    );
    // 早期リターンも効く
    assert_eq!(
        run(
            "function f(x: String) { let! s: Integer | void = x.indexOf('a'); if s is void { return 0; } s + 1 } console.log(f('ba'));"
        ),
        "2\n"
    );
    // ブロックの中の代入は外にも効く
    rejects("let! s: String | void = 'a'; { s = void; } s.length;", Code::MaybeVoid);
}

#[test]
fn let_bang_narrowing_is_undone_where_it_can_change() {
    // ループの本体で代入するものは、本体の頭では注釈の型（2 周目は void かもしれない）
    rejects(
        "let! s: String | void = 'a';
        if s is String { for i in [1, 2] { s.length; s = void; } }",
        Code::MaybeVoid,
    );
    // 関数やラムダから代入されるものは絞らない（いつ書き換わるか分からない）
    rejects(
        "let! s: String | void = 'a';
        let clear = () => { s = void; };
        if s is void { 0 } else { clear(); s.length };",
        Code::MaybeVoid,
    );
    // 関数の本体は後で呼ばれるので、外の絞り込みは持ち込まない
    rejects(
        "let! s: String | void = 'a';
        let len = () => s.length;",
        Code::MaybeVoid,
    );
    // && の右辺の代入は、後ろでは注釈の型に戻る
    rejects(
        "let! s: String | void = 'a';
        let c = 1 > 2 && { s = void; true };
        s.length;",
        Code::MaybeVoid,
    );
    // レビュー（PR 12）で見つかったもの
    // 1. 関数の中のブロックの let! は、ブロックの外の代入を隠さない
    rejects(
        "let! s: String | void = 'a';
        let clear = () => { { let! s = 0; } s = void; };
        if s is void { 0 } else { clear(); s.length };",
        Code::MaybeVoid,
    );
    rejects(
        "let! s: String | void = 'a';
        function g(flag) { if flag { let! s = 1; } s = void; }
        if s is void { 0 } else { g(true); s.length };",
        Code::MaybeVoid,
    );
    // 関数の中で自分で let! したものへの代入は、外の s を崩さない
    assert_eq!(
        run("let! s: String | void = 'a';
            let f = () => { let! s = 0; s = 1; };
            if s is void { 0 } else { f(); console.log(s.length) };"),
        "1\n"
    );
    // 2. && / || の右辺で代入したものには、左辺の絞り込みが効かない
    rejects(
        "let! s: String | void = 'a';
        if !(s is void) && { s = void; true } { s.length; }",
        Code::MaybeVoid,
    );
    rejects(
        "let! s: String | void = 'a';
        if s is void || { s = void; false } { 0 } else { s.length; }",
        Code::MaybeVoid,
    );
    // 3. `is T s` の s と同じ名前の外の let! に else で代入する
    rejects(
        "let! s: String | void = 'a';
        let v: Integer | String = 1;
        if v is String s { 0 } else { s = void; };
        s.length;",
        Code::MaybeVoid,
    );
    // 4. ブロックで後から let! する名前に、その前で代入すると外の変数に入る
    rejects(
        "let! s: String | void = 'a';
        { s = void; let! s = 1; }
        s.length;",
        Code::MaybeVoid,
    );
    rejects(
        "let! s: String | void = 'a';
        { { s = void; let! s = 1; } let! s = 2; }
        s.length;",
        Code::MaybeVoid,
    );
    rejects("let s = 'a'; { s = 'b'; let! s = 1; }", Code::LetReassign);
}

// ---------------------------------------------------------------- 戻り値の型

#[test]
fn return_annotation_types_the_call() {
    // 注釈の型が呼び出しの型になる
    run("function name(): String { 'ぴよ' } let n: Integer = name().length; console.log(n);");
    let msg = rejects(
        "function piyoCount(): Integer { 1 } let s: String = piyoCount();",
        Code::TypeMismatch,
    );
    assert!(msg.contains("`s` should be String, but it is Integer"), "{}", msg);
    // T | void を返すなら、使う前に is で確かめる
    rejects(
        "function lookUp(c: Boolean): String | void { if c { 'a' } } lookUp(true).length;",
        Code::MaybeVoid,
    );
    run("function lookUp(c: Boolean): String | void { if c { 'a' } }
        let s = lookUp(true);
        if s is void { console.log('なし'); } else { console.log(s.length); }");
    // method の注釈も呼び出しの型になる（当てはまりうるメソッドの戻り値を合わせる）
    rejects(
        "record Piyo { name: String }
        method greet(p: Piyo): String { 'ぴよ' }
        let n: Integer = Piyo { name: 'a' }.greet;",
        Code::TypeMismatch,
    );
    // 注釈のないメソッドが一つでも当てはまりうるなら分からない（黙る）
    run("record Piyo { name: String }
        record Wall { h: Integer }
        method greet(p: Piyo): String { 'ぴよ' }
        method greet(w: Wall) { 1 }
        function g(x) { let n: Integer = x.greet; n }
        console.log(g(Wall { h: 1 }));");
}

#[test]
fn return_values_must_fit_the_annotation() {
    // 本体の最後の式
    let msg = rejects("function f(): String { 1 }", Code::ReturnMismatch);
    assert!(
        msg.contains("`f` should return String, but it returns Integer"),
        "{}",
        msg
    );
    assert!(msg.contains("test.csp:1:24"), "{}", msg);
    // return の値
    let msg = rejects(
        "function f(n: Integer): String {\n  if n > 0 { return n; }\n  'x'\n}",
        Code::ReturnMismatch,
    );
    assert!(msg.contains("test.csp:2:21"), "{}", msg);
    // 値のない return は void
    rejects("function f(): String { return; }", Code::ReturnMismatch);
    // else のない if は void かもしれない
    let msg = rejects("function f(c: Boolean): String { if c { 'a' } }", Code::ReturnMismatch);
    assert!(msg.contains("returns void"), "{}", msg);
    // method も同じ
    rejects("method speak(n: Integer): String { n }", Code::ReturnMismatch);
    // 早期リターンの後ろは、残った枝の型
    run(
        "function len(c: Boolean): Integer { let s = if c { 'ab' }; if s is void { return 0; } s.length } console.log(len(true));",
    );
    // void を返すと宣言すれば、最後が文でもよい
    run("function hello(): void { console.log('こんにちは'); } hello();");
    // ラムダの中の return はラムダから抜けるだけ（外の関数の戻り値ではない）
    run("function f(): String { let g = () => { return 1; }; console.log(g()); 'a' } console.log(f());");
    // 分からない値は黙る（実行時に確かめる）
    run("function f(x): String { x } console.log(f('a'));");
    // 必ず抜けるなら何も返さない
    run("function f(): String { error!('だめ') } console.log(1);");
}

#[test]
fn return_annotation_is_checked_at_runtime() {
    let msg = runtime_error("@unchecked(\"テスト\") function f(): String { 1 } f();");
    assert!(
        msg.contains("`f` は String を返すはずですが、Integer を返しました"),
        "{}",
        msg
    );
    // 実行時でも T | void は通る
    assert_eq!(
        run("function f(c: Boolean): String | void { if c { 'a' } } console.log(f(false)); console.log(f(true));"),
        "void\na\n"
    );
    // 末尾呼び出しの先の値も確かめる
    let msg = runtime_error(
        "function g(x) { x }
        @unchecked(\"テスト\") function f(x): String { g(x) }
        f(1);",
    );
    assert!(msg.contains("`f` は String を返すはず"), "{}", msg);
    // method も（callNextMethod の先から返った値も）
    let msg = runtime_error(
        "record Piyo { name: String }
        @unchecked(\"テスト\") method speak(p: Piyo): Integer { p.name }
        Piyo { name: 'a' }.speak;",
    );
    assert!(msg.contains("`speak` は Integer を返すはず"), "{}", msg);
}

#[test]
fn return_annotation_keeps_tail_calls() {
    // 注釈つきの末尾再帰でもスタックが溢れない（同じ注釈は一つにまとめる）
    assert_eq!(
        run("function down(n: Integer): Integer { if n > 0 { down(n - 1) } else { 0 } } console.log(down(100000));"),
        "0\n"
    );
    assert_eq!(
        run(
            "function even?(n: Integer): Boolean { if n > 0 { odd?(n - 1) } else { true } }
            function odd?(n: Integer): Boolean { if n > 0 { even?(n - 1) } else { false } }
            console.log(even?(100001));"
        ),
        "false\n"
    );
}

#[test]
fn return_annotation_type_names_are_checked() {
    let msg = rejects("function f(): Strng { 'a' }", Code::Undefined);
    assert!(msg.contains("String"), "{}", msg);
}

#[test]
fn return_types_from_imports_and_repl() {
    // REPL で前に定義した function / method の戻り値の型も使う
    let mut it = Interp::new("test.csp");
    eval_repl(&mut it, "function name(): String { 'a' }").unwrap();
    eval_repl(&mut it, "record Piyo { size: Integer }").unwrap();
    eval_repl(&mut it, "method big(p: Piyo): Integer { p.size * 2 }").unwrap();
    let e = eval_repl(&mut it, "let n: Integer = name();")
        .err()
        .expect("止まるはず");
    assert_eq!(e.code, Code::TypeMismatch);
    let e = eval_repl(&mut it, "let s: String = Piyo { size: 1 }.big;")
        .err()
        .expect("止まるはず");
    assert_eq!(e.code, Code::TypeMismatch);
    eval_repl(&mut it, "let s: String = name();").unwrap();
}

// ---------------------------------------------------------------- リストの要素の型

#[test]
fn list_element_types_are_checked() {
    let msg = rejects("let xs: List[Integer] = ['a'];", Code::TypeMismatch);
    assert!(
        msg.contains("`xs` should be List[Integer], but it is List[String]"),
        "{}",
        msg
    );
    let msg = rejects(
        "function sum(xs: List[Integer]) { xs } sum([1, 'a']);",
        Code::TypeMismatch,
    );
    assert!(msg.contains("List[Integer | String]"), "{}", msg);
    // 空リストはどの要素の型でもよい
    run("let xs: List[String] = []; console.log(xs);");
    // 要素の型の分からないリスト（注釈なし・組み込みの戻り値）は黙る
    run("let xs: List[Integer] = [1, 2].map((x) => x + 1); console.log(xs);");
    run("function f(xs: List) { let ys: List[Integer] = xs; ys } console.log(f([1]));");
    // 共変：List[Piyo] は List[Bird] として通る（リストは書き換えられない）
    run("record Bird { name: String }
        record Piyo : Bird { size: Integer }
        let bs: List[Bird] = [Piyo { name: 'p', size: 1 }];
        console.log(bs.length);");
    // 入れ子
    rejects("let xss: List[List[Integer]] = [[1], ['a']];", Code::TypeMismatch);
    // 戻り値の注釈と組み合わせて
    rejects("function names(): List[String] { [1, 2] }", Code::ReturnMismatch);
    // method の引数（どのメソッドも受け取れない）
    rejects("method total(xs: List[Integer]) { 0 } total(['a']);", Code::NoMethod);
}

#[test]
fn list_elements_carry_their_type() {
    // for の変数
    rejects("let xs = [1, 2]; for x in xs { x.length; }", Code::NoMethod);
    run("let xs = ['ab', 'c']; for x in xs { console.log(x.length); }");
    // 添字（範囲外は実行時のエラーなので void は足さない）
    rejects("let xs = ['a']; let n: Integer = xs[0];", Code::TypeMismatch);
    run("let xs = [[1, 2]]; console.log(xs[0][1] + 1);");
    // 文字列の添字と for は String
    rejects("let s = 'abc'; let n: Integer = s[0];", Code::TypeMismatch);
    // リストのパターン
    rejects(
        "let xs: List[String] = ['a']; if xs is [x, ...rest] { let n: Integer = x; }",
        Code::TypeMismatch,
    );
    run(
        "function sum(ns: List[Integer]): Integer { if ns is [n, ...rest] { n + sum(rest) } else { 0 } }
        console.log(sum([1, 2, 3]));",
    );
    // void かもしれないリストを is で確かめた後も要素の型は残る
    rejects(
        "let c = 1; let xs: List[String] | void = if eq?(c, 1) { ['a'] };
        if xs is List ys { let n: Integer = ys[0]; }",
        Code::TypeMismatch,
    );
}

#[test]
fn builtin_list_functions_keep_the_element_type() {
    // first / last / find は空なら void
    rejects("let xs = [1, 2]; xs.first + 1;", Code::MaybeVoid);
    rejects("let xs = ['a']; xs.find((x) => true).length;", Code::MaybeVoid);
    run("let xs = [1, 2]; let x = xs.first; if x is void { 0 } else { console.log(x + 1); }");
    // rest / reverse / sort / filter は同じ要素の型
    rejects("let xs: List[String] = [1, 2].rest.reverse.sort;", Code::TypeMismatch);
    rejects("let xs: List[String] = [1].filter((x) => true);", Code::TypeMismatch);
    // push は足した値の型も入る
    rejects("let xs: List[Integer] = [1].push('a');", Code::TypeMismatch);
    run("let xs: List[Integer] = [1].push(2); console.log(xs);");
    // 要素の型の分からないリストの first は今まで通り黙る
    run("function f(xs: List) { xs.first + 1 } console.log(f([1]));");
    // 利用者が同じ条件のメソッドで置き換えたら、組み込みの意味とは限らないので黙る
    run("method first(xs: List) { 0 } let xs = ['a']; console.log(xs.first + 1);");
}
