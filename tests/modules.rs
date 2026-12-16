//! モジュール（import / export）のテスト。一時ディレクトリにファイルを書いて実行する。

use conspire::diag::{Code, Diagnostic};
use conspire::{Interp, eval_repl, run_file_capture};
use std::path::{Path, PathBuf};

/// テストごとの一時ディレクトリに (名前, 中身) のファイルを書き、そのディレクトリを返す
fn files(test: &str, fs: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("conspire-modules-{}-{}", std::process::id(), test));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, src) in fs {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, src).unwrap();
    }
    dir
}

fn run_in(dir: &Path, main: &str) -> Result<String, Diagnostic> {
    run_file_capture(dir.join(main).to_str().unwrap())
}

fn run(dir: &Path, main: &str) -> String {
    match run_in(dir, main) {
        Ok(out) => out,
        Err(d) => panic!(
            "失敗しました: {}",
            d.render_short(d.file.as_deref().map(String::as_str).unwrap_or(main))
        ),
    }
}

fn fails(dir: &Path, main: &str, code: Code) -> Diagnostic {
    match run_in(dir, main) {
        Ok(out) => panic!("{:?} を期待しましたが成功しました: {}", code, out),
        Err(d) => {
            assert_eq!(d.code, code, "{}", d.render_short("?"));
            d
        }
    }
}

fn msg(d: &Diagnostic) -> String {
    d.args.join(" ")
}

/// ConspireScript の文字列リテラルに埋め込むパス（Windows の `\` がエスケープ扱いされないよう `/` にする）
fn import_spec(p: &Path) -> String {
    p.to_str().unwrap().replace('\\', "/")
}

// ---------------------------------------------------------------- 基本

#[test]
fn exported_names_are_usable_unqualified() {
    let dir = files(
        "basic",
        &[
            (
                "honi.csp",
                "export function find(xs, x) { xs.contains?(x) }
                 export let answer = 42;
                 export record Bone { name: String, size: Integer }
                 function secret() { 'ひみつ' }",
            ),
            (
                "main.csp",
                "import 'honi';
                 let b = Bone { name: '大腿骨', size: 3 };
                 console.log(find([1, 2], 2), answer, b.name, b.size);",
            ),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "true 42 大腿骨 3\n");
}

#[test]
fn names_without_export_are_hidden() {
    let dir = files(
        "hidden",
        &[
            ("honi.csp", "function secret() { 'ひみつ' }\nlet hidden = 1;"),
            ("a.csp", "import 'honi';\nconsole.log(secret());"),
            ("b.csp", "import 'honi';\nconsole.log(hidden);"),
        ],
    );
    assert!(run_in(&dir, "a.csp").is_err());
    assert!(run_in(&dir, "b.csp").is_err());
}

#[test]
fn import_can_narrow_names() {
    let dir = files(
        "narrow",
        &[
            (
                "honi.csp",
                "export function find(x) { 'honi' }\nexport function other(x) { 'other' }",
            ),
            ("ok.csp", "import 'honi' { find };\nconsole.log(find(1));"),
            ("hidden.csp", "import 'honi' { find };\nconsole.log(other(1));"),
            ("missing.csp", "import 'honi' { nothing };"),
        ],
    );
    assert_eq!(run(&dir, "ok.csp"), "honi\n");
    assert!(run_in(&dir, "hidden.csp").is_err());
    let d = fails(&dir, "missing.csp", Code::Module);
    assert!(msg(&d).contains("`nothing` を export していません"), "{}", msg(&d));
    assert_eq!((d.line, d.col), (1, 17));
}

#[test]
fn importing_a_record_brings_its_accessors() {
    let dir = files(
        "record",
        &[
            ("bird.csp", "export record Bird { name: String }"),
            (
                "main.csp",
                "import 'bird' { Bird };\nconsole.log(Bird { name: 'ぴよ' }.name);",
            ),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "ぴよ\n");
}

#[test]
fn paths_are_relative_to_the_importing_file() {
    let dir = files(
        "relative",
        &[
            ("lib/a.csp", "import 'b';\nexport function a() { 'a' + b() }"),
            ("lib/b.csp", "import '../util/c';\nexport function b() { 'b' + c() }"),
            ("util/c.csp", "export function c() { 'c' }"),
            ("main.csp", "import 'lib/a';\nconsole.log(a());"),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "abc\n");
}

#[test]
fn missing_file_is_an_error() {
    let dir = files("missing-file", &[("main.csp", "import 'nowhere';")]);
    let d = fails(&dir, "main.csp", Code::Module);
    assert!(msg(&d).contains("見つかりません"), "{}", msg(&d));
}

#[test]
fn imports_must_be_at_the_top_level() {
    let dir = files(
        "top-level",
        &[
            ("honi.csp", "export function f() { 1 }"),
            ("a.csp", "function g() { import 'honi'; }"),
            ("b.csp", "function g() { export let x = 1; x }"),
            ("c.csp", "export let! x = 1;"),
            ("d.csp", "export console.log(1);"),
        ],
    );
    for f in ["a.csp", "b.csp", "c.csp", "d.csp"] {
        fails(&dir, f, Code::Syntax);
    }
}

// ---------------------------------------------------------------- 一回だけ・循環

#[test]
fn each_file_is_loaded_and_run_once() {
    let dir = files(
        "once",
        &[
            ("shared.csp", "console.log('shared を実行');\nexport let n = 1;"),
            ("a.csp", "import 'shared';\nexport let a = n + 1;"),
            ("b.csp", "import './shared';\nexport let b = n + 2;"),
            (
                "main.csp",
                "import 'a';\nimport 'b';\nimport 'shared' { n };\nconsole.log(a, b, n);",
            ),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "shared を実行\n2 3 1\n");
}

#[test]
fn dependencies_run_before_the_importer() {
    // import は実行の前にまとめて読み込む（ファイルの途中に書いてもよい）
    let dir = files(
        "order",
        &[
            ("a.csp", "console.log('a');\nexport let x = 1;"),
            ("main.csp", "console.log('main');\nimport 'a';\nconsole.log(x);"),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "a\nmain\n1\n");
}

#[test]
fn circular_imports_are_errors() {
    let dir = files(
        "cycle",
        &[
            ("a.csp", "import 'b';\nexport let a = 1;"),
            ("b.csp", "import 'c';\nexport let b = 1;"),
            ("c.csp", "\nimport 'a';\nexport let c = 1;"),
            ("main.csp", "import 'a';"),
            ("self.csp", "import 'self';"),
        ],
    );
    let d = fails(&dir, "main.csp", Code::Module);
    assert!(msg(&d).contains("循環"), "{}", msg(&d));
    assert!(msg(&d).contains("a.csp → "), "{}", msg(&d));
    // 循環を閉じた import の場所（c.csp の 2 行目）を指す
    assert!(d.file.as_deref().unwrap().ends_with("c.csp"), "{:?}", d.file);
    assert_eq!(d.line, 2);
    // 実行するファイル自身を import し返しても循環
    let d = fails(&dir, "self.csp", Code::Module);
    assert!(msg(&d).contains("循環"), "{}", msg(&d));
}

// ---------------------------------------------------------------- 同じ名前

#[test]
fn same_name_from_two_modules_is_an_error() {
    let dir = files(
        "clash",
        &[
            ("a.csp", "export function find(x) { 'a' }"),
            (
                "b.csp",
                "export function find(x) { 'b' }\nexport function other() { 'other' }",
            ),
            ("main.csp", "import 'a';\nimport 'b';\nconsole.log(find(1));"),
            (
                "narrowed.csp",
                "import 'a';\nimport 'b' { other };\nconsole.log(find(1), other());",
            ),
            ("vars-a.csp", "export let x = 1;"),
            ("vars-b.csp", "export let x = 1;"),
            ("vars.csp", "import 'vars-a';\nimport 'vars-b';"),
        ],
    );
    let d = fails(&dir, "main.csp", Code::Module);
    assert!(
        msg(&d).contains("a.csp と ") && msg(&d).contains("b.csp の両方"),
        "{}",
        msg(&d)
    );
    assert_eq!(d.line, 2);
    assert_eq!(run(&dir, "narrowed.csp"), "a other\n");
    // 値が同じでも別のモジュールの変数ならぶつかる
    fails(&dir, "vars.csp", Code::Module);
}

#[test]
fn own_definition_cannot_reuse_an_imported_name() {
    let dir = files(
        "own",
        &[
            ("a.csp", "export function find(x) { 'a' }\nexport let x = 1;"),
            ("fn.csp", "import 'a';\nfunction find(x) { 'main' }"),
            ("var.csp", "import 'a';\nlet x = 2;"),
            // 変数と関数は名前空間が別なので、関数 find と変数 find はぶつからない
            ("ns.csp", "import 'a' { find };\nlet x = 2;\nconsole.log(x, find(0));"),
            // ブロックの中のシャドーイングはよい
            (
                "inner.csp",
                "import 'a';\nfunction g() { let x = 5; x }\nconsole.log(g(), x);",
            ),
        ],
    );
    let d = fails(&dir, "fn.csp", Code::Module);
    assert!(msg(&d).contains("import しているので"), "{}", msg(&d));
    fails(&dir, "var.csp", Code::Module);
    assert_eq!(run(&dir, "ns.csp"), "2 a\n");
    assert_eq!(run(&dir, "inner.csp"), "5 1\n");
}

#[test]
fn separately_declared_generics_clash_even_when_types_differ() {
    // 別々に宣言された同じ名前の総称関数は、メソッドの型が違っても import でエラー（2026-12-14 利用者の決定）
    let dir = files(
        "separate-generics",
        &[
            (
                "circle.csp",
                "export record Circle { r: Integer }\nexport method area(c: Circle) { 3 * c.r * c.r }",
            ),
            (
                "square.csp",
                "export record Square { side: Integer }\nexport method area(s: Square) { s.side * s.side }",
            ),
            ("main.csp", "import 'circle';\nimport 'square';"),
            // 名前を絞れば避けられる
            (
                "narrowed.csp",
                "import 'circle';\nimport 'square' { Square };\nconsole.log(area(Circle { r: 1 }), Square { side: 2 }.side);",
            ),
        ],
    );
    let d = fails(&dir, "main.csp", Code::Module);
    assert!(msg(&d).contains("`area`") && msg(&d).contains("両方"), "{}", msg(&d));
    assert_eq!(d.line, 2);
    assert_eq!(run(&dir, "narrowed.csp"), "3 2\n");
}

#[test]
fn methods_can_be_added_to_an_imported_generic() {
    let dir = files(
        "extend",
        &[
            (
                "shape.csp",
                "export generic area(s);\nexport record Circle { r: Integer }\nmethod area(c: Circle) { 3 * c.r * c.r }",
            ),
            // 別のモジュールが、型違いのメソッドを足して公開する
            (
                "square.csp",
                "import 'shape' { area };\nexport record Square { side: Integer }\nexport method area(s: Square) { s.side * s.side }",
            ),
            (
                "main.csp",
                "import 'shape';\nimport 'square';\nconsole.log(area(Circle { r: 1 }), area(Square { side: 2 }));",
            ),
            // 同じ型のメソッドを別のモジュールから足すのはエラー（黙って置き換えない）
            ("steal.csp", "import 'shape';\nmethod area(c: Circle) { 0 }"),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "3 4\n");
    let d = fails(&dir, "steal.csp", Code::Runtime);
    assert!(msg(&d).contains("別のモジュール"), "{}", msg(&d));
}

// ---------------------------------------------------------------- conspire.base

#[test]
fn explicit_imports_win_over_conspire_base() {
    let dir = files(
        "base",
        &[
            ("honi.csp", "export function find(x, y) { 'honi の find' }"),
            ("main.csp", "import 'honi';\nconsole.log(find('abc', 'b'));"),
            // import しなければ conspire.base の find（文字列ライブラリ）
            ("plain.csp", "console.log('abc'.find(c => eq?(c, 'b')));"),
            // conspire.base も名前を絞って明示的に import できる
            (
                "explicit.csp",
                "import conspire.base { length };\nconsole.log('ぴよ'.length);",
            ),
            ("unknown.csp", "import conspire.nothing;"),
            (
                "corpse.csp",
                "import corpse { class };\nclass P { name: String; }\nconsole.log(P { name: 'p' }.name);",
            ),
            ("corpse-bad.csp", "import corpse { piyo };"),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "honi の find\n");
    assert_eq!(run(&dir, "plain.csp"), "b\n");
    assert_eq!(run(&dir, "explicit.csp"), "2\n");
    let d = fails(&dir, "unknown.csp", Code::Module);
    assert!(msg(&d).contains("conspire.nothing"), "{}", msg(&d));
    assert_eq!(run(&dir, "corpse.csp"), "p\n");
    fails(&dir, "corpse-bad.csp", Code::Module);
}

#[test]
fn macros_stay_in_their_file() {
    let dir = files(
        "macros",
        &[
            (
                "m.csp",
                "macro twice { ($x:expr) => { $x * 2 } }\nexport function four() { twice(2) }",
            ),
            ("main.csp", "import 'm';\nconsole.log(four());"),
            ("leak.csp", "import 'm';\nconsole.log(twice(3));"),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "4\n");
    assert!(run_in(&dir, "leak.csp").is_err());
}

// ---------------------------------------------------------------- 静的検査

#[test]
fn checker_sees_imported_functions_and_records() {
    let dir = files(
        "check",
        &[
            (
                "lib.csp",
                "export function greet(name: String) { 'やあ ' + name }
                 export record Note { title: String | void }
                 export generic size(x);
                 method size(n: Note) { 1 }",
            ),
            ("arity.csp", "import 'lib';\nconsole.log('走った');\ngreet('a', 'b');"),
            ("type.csp", "import 'lib';\ngreet(1);"),
            (
                "field.csp",
                "import 'lib';\nlet n = Note { title: 'x' };\nn.title.length;",
            ),
            (
                "narrowed.csp",
                "import 'lib';\nlet n = Note { title: 'x' };\nlet t = n.title;\nconsole.log(if t is void { 0 } else { t.length });",
            ),
            ("method.csp", "import 'lib';\nsize('a');"),
        ],
    );
    // 実行する前に止まる（'走った' は出ない）
    let d = fails(&dir, "arity.csp", Code::Arity);
    assert_eq!(d.line, 3);
    assert!(d.file.is_none());
    fails(&dir, "type.csp", Code::TypeMismatch);
    fails(&dir, "field.csp", Code::MaybeVoid);
    assert_eq!(run(&dir, "narrowed.csp"), "1\n");
    fails(&dir, "method.csp", Code::NoMethod);
}

#[test]
fn imported_modules_are_checked_too() {
    let dir = files(
        "check-dep",
        &[
            ("bad.csp", "\nexport function f(x: String) { x }\nlet y: Integer = 'a';"),
            ("main.csp", "import 'bad';\nconsole.log(f('a'));"),
        ],
    );
    let d = fails(&dir, "main.csp", Code::TypeMismatch);
    assert!(d.file.as_deref().unwrap().ends_with("bad.csp"), "{:?}", d.file);
    assert_eq!(d.line, 3);
}

#[test]
fn runtime_errors_point_at_the_defining_file() {
    let dir = files(
        "runtime",
        &[
            (
                "lib.csp",
                "export function boom(x) {\n  @unchecked('試験') let y: Integer = x;\n  y\n}",
            ),
            ("main.csp", "import 'lib';\nconsole.log(boom('a'));"),
        ],
    );
    let d = fails(&dir, "main.csp", Code::Runtime);
    assert!(d.file.as_deref().unwrap().ends_with("lib.csp"), "{:?}", d.file);
    assert_eq!(d.line, 2);
}

// ---------------------------------------------------------------- interrogate・REPL

#[test]
fn who_names_the_defining_module() {
    let dir = files(
        "who",
        &[
            ("lib.csp", "export function f() { 1 }\nexport record R { a: Integer }"),
            ("main.csp", "import 'lib';\nconsole.log(f.WHO, R.WHO, length.WHO);"),
        ],
    );
    let out = run(&dir, "main.csp");
    let parts: Vec<&str> = out.trim_end().split(' ').collect();
    assert!(
        parts[0].ends_with("lib.csp") && parts[1].ends_with("lib.csp"),
        "{}",
        out
    );
    assert_eq!(parts[2], "conspire.base");
}

#[test]
fn repl_can_import() {
    let dir = files("repl", &[("lib.csp", "export function f() { 'lib' }")]);
    let mut it = Interp::new("repl");
    let path = import_spec(&dir.join("lib"));
    let v = eval_repl(&mut it, &format!("import '{}';\nf()", path))
        .unwrap()
        .unwrap();
    assert_eq!(v.repr(), "'lib'");
    // 同じファイルを何度 import してもよい
    eval_repl(&mut it, &format!("import '{}';", path)).unwrap();
    // 前の入力で定義した名前とぶつかる import はエラー
    let dir2 = files("repl2", &[("other.csp", "export function g() { 1 }")]);
    eval_repl(&mut it, "function g() { 2 }").unwrap();
    let other = import_spec(&dir2.join("other"));
    let Err(d) = eval_repl(&mut it, &format!("import '{}';", other)) else {
        panic!("エラーを期待しました");
    };
    assert_eq!(d.code, Code::Module);
}

#[test]
fn exported_classes_and_unchecked_definitions() {
    let dir = files(
        "class",
        &[
            (
                "bird.csp",
                "import corpse;
                 export class Piyo { name: String; speak(self) { self.name + '：ぴよ！' } }
                 export generic speak(self);
                 @unchecked(\"試験\") export function loose(x) { x }
                 export @unchecked(\"試験\") function loose2(x) { x }",
            ),
            (
                "main.csp",
                "import 'bird';\nconsole.log(Piyo { name: 'ぴよ' }.speak, loose(1), loose2(2));",
            ),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "ぴよ：ぴよ！ 1 2\n");
}

// ---------------------------------------------------------------- PR 9 の追加の指示

#[test]
fn accessors_with_the_same_field_name_are_merged() {
    // record のアクセサは例外：別々のモジュールの同じフィールド名は自動でまとめる
    let dir = files(
        "accessors",
        &[
            ("bird.csp", "export record Bird { name: String, wings: Integer }"),
            ("dog.csp", "export record Dog { name: String | void }"),
            (
                "main.csp",
                "import 'bird';
                 import 'dog';
                 let b = Bird { name: 'ぴよ', wings: 2 };
                 let d = Dog { name: 'ぽち' };
                 console.log(b.name, d.name, name(b), b.name.length);",
            ),
            // まとめた後もフィールドの型は効く（Dog の name は void かもしれない）
            (
                "check.csp",
                "import 'bird';\nimport 'dog';\nDog { name: 'ぽち' }.name.length;",
            ),
            // 自分のレコードの name も同じ総称関数に入る
            (
                "own.csp",
                "import 'bird';\nimport 'dog';\nrecord Cat { name: String }\nconsole.log(Cat { name: 'たま' }.name, Bird { name: 'ぴよ', wings: 2 }.name);",
            ),
            // アクセサでない総称関数とはまとめない
            (
                "named.csp",
                "export generic name(x);\nmethod name(x: Integer) { 'いち' }",
            ),
            ("clash.csp", "import 'bird';\nimport 'named';"),
        ],
    );
    assert_eq!(run(&dir, "main.csp"), "ぴよ ぽち ぴよ 2\n");
    fails(&dir, "check.csp", Code::MaybeVoid);
    assert_eq!(run(&dir, "own.csp"), "たま ぴよ\n");
    fails(&dir, "clash.csp", Code::Module);
}

#[test]
fn dependencies_cannot_replace_conspire_base_methods() {
    let dir = files(
        "base-replace",
        &[
            ("dep.csp", "method length(s: String) { 0 }\nexport let x = 1;"),
            ("main.csp", "import 'dep';\nconsole.log(x);"),
            // 実行するファイルは今まで通り置き換えられる
            ("own.csp", "method length(s: String) { 0 }\nconsole.log('ぴよ'.length);"),
            // 新しい型へのメソッドは足せる
            (
                "add.csp",
                "export record Box { items: Integer }\nmethod length(b: Box) { b.items }",
            ),
            (
                "add-main.csp",
                "import 'add';\nconsole.log(Box { items: 3 }.length, 'ab'.length);",
            ),
        ],
    );
    let d = fails(&dir, "main.csp", Code::Runtime);
    assert!(msg(&d).contains("conspire.base"), "{}", msg(&d));
    assert!(d.file.as_deref().unwrap().ends_with("dep.csp"), "{:?}", d.file);
    assert_eq!(run(&dir, "own.csp"), "0\n");
    assert_eq!(run(&dir, "add-main.csp"), "3 2\n");
}

/// 静的検査を外して実行する（実行時のエラーの場所を見る）
fn runtime_error_unchecked(dir: &Path, main: &str) -> Diagnostic {
    let path = dir.join(main);
    let src = std::fs::read_to_string(&path).unwrap();
    let mut it = Interp::new(path.to_str().unwrap());
    it.static_check = false;
    it.captured = Some(String::new());
    match conspire::run_source(&mut it, &src) {
        Ok(()) => panic!("エラーを期待しました"),
        Err(d) => d,
    }
}

#[test]
fn tail_call_errors_point_at_the_calling_file() {
    let dir = files(
        "tail",
        &[
            (
                "lib.csp",
                "export function arity(x) {\n  two(x)\n}
function two(a, b) { a }
export function dispatch(x) {\n  size(x)\n}
generic size(x);
export function native(s) {\n  s.slice(5)\n}",
            ),
            ("a.csp", "import 'lib';\nconsole.log(arity(1));"),
            ("b.csp", "import 'lib';\nconsole.log(dispatch(1));"),
            ("c.csp", "import 'lib';\nconsole.log(native('ab'));"),
        ],
    );
    for (main, line) in [("a.csp", 2), ("b.csp", 6), ("c.csp", 10)] {
        let d = runtime_error_unchecked(&dir, main);
        assert!(
            d.file.as_deref().is_some_and(|f| f.ends_with("lib.csp")),
            "{}: {:?} {}",
            main,
            d.file,
            msg(&d)
        );
        assert_eq!(d.line, line, "{}: {}", main, msg(&d));
    }
}

#[test]
fn unchecked_import_is_a_syntax_error() {
    let dir = files(
        "unchecked-import",
        &[
            ("lib.csp", "export let x = 1;"),
            ("main.csp", "@unchecked('試験') import 'lib';\nconsole.log(x);"),
        ],
    );
    let d = fails(&dir, "main.csp", Code::Syntax);
    assert!(msg(&d).contains("@unchecked"), "{}", msg(&d));
}

#[test]
fn dependencies_cannot_wrap_conspire_base_methods() {
    // :around / :before / :after も組み込みの挙動を変えられるので、依存モジュールからは重ねられない（PR 9 のレビュー）
    let dir = files(
        "base-wrap",
        &[
            (
                "around.csp",
                "method length :around (s: String) { 0 }\nexport let x = 1;",
            ),
            (
                "before.csp",
                "method length :before (s) { console.log('前') }\nexport let x = 1;",
            ),
            ("main-around.csp", "import 'around';\nconsole.log('abc'.length);"),
            ("main-before.csp", "import 'before';\nconsole.log('abc'.length);"),
            // 実行するファイルは重ねられる
            (
                "own.csp",
                "method length :around (s: String) { 0 }\nconsole.log('abc'.length);",
            ),
            // 自分の型だけに当てはまる :around は依存モジュールでもよい
            (
                "box.csp",
                "export record Box { n: Integer }\nmethod length(b: Box) { b.n }\nmethod length :around (b: Box) { callNextMethod() * 10 }",
            ),
            (
                "main-box.csp",
                "import 'box';\nconsole.log(Box { n: 2 }.length, 'abc'.length);",
            ),
        ],
    );
    for f in ["main-around.csp", "main-before.csp"] {
        let d = fails(&dir, f, Code::Runtime);
        assert!(msg(&d).contains("実行するファイルだけ"), "{}", msg(&d));
    }
    assert_eq!(run(&dir, "own.csp"), "0\n");
    assert_eq!(run(&dir, "main-box.csp"), "20 3\n");
}

#[test]
fn failed_repl_import_leaves_no_names() {
    let dir = files(
        "repl-atomic",
        &[
            ("a.csp", "export function fromA() { 'a' }"),
            ("b.csp", "export function clash() { 'b' }"),
            ("c.csp", "export function clash() { 'c' }"),
        ],
    );
    let p = |n: &str| import_spec(&dir.join(n));
    let mut it = Interp::new("repl");
    let src = format!("import '{}';\nimport '{}';\nimport '{}';", p("a"), p("b"), p("c"));
    assert!(eval_repl(&mut it, &src).is_err());
    // 失敗した入力の import は一つも残らない
    assert!(eval_repl(&mut it, "fromA()").is_err());
    assert!(eval_repl(&mut it, "clash()").is_err());
    // やり直せる
    let v = eval_repl(&mut it, &format!("import '{}';\nfromA()", p("a")))
        .unwrap()
        .unwrap();
    assert_eq!(v.repr(), "'a'");
}

#[test]
fn reimporting_same_module_with_primitive_exports_succeeds() {
    let dir = files(
        "reimport-prim",
        &[
            (
                "a.csp",
                "export let N = 42;\nexport let S = 'ok';\nexport let B = true;\nexport let V = void;\nexport let C = console;",
            ),
            ("b.csp", "export let N = 42;\nexport let C = console;"),
            (
                "ok.csp",
                "import 'a';\nimport './a';\nimport 'a' { N, S, C };\nconsole.log(N, S, B, V);",
            ),
            ("clash-num.csp", "import 'a' { N };\nimport 'b' { N };"),
            ("clash-console.csp", "import 'a' { C };\nimport 'b' { C };"),
        ],
    );
    assert_eq!(run(&dir, "ok.csp"), "42 ok true void\n");
    fails(&dir, "clash-num.csp", Code::Module);
    fails(&dir, "clash-console.csp", Code::Module);
}

#[test]
fn dependency_cannot_replace_builtin_void_method_via_capital_void() {
    let dir = files(
        "dep-void",
        &[
            ("bad.csp", "method orElse(x: Void, y) { 'hijacked' }"),
            ("main.csp", "import 'bad';\nconsole.log(void.orElse('ok'));"),
        ],
    );
    let d = fails(&dir, "main.csp", Code::Runtime);
    assert!(msg(&d).contains("実行するファイルだけ"), "{}", msg(&d));
}

#[test]
fn imported_return_types_are_used_by_the_checker() {
    let dir = files(
        "imported_return_types",
        &[
            (
                "honi.csp",
                "export function boneName(): String { 'ほね' }
                export record Bone { size: Integer }
                export method weight(b: Bone): Integer { b.size * 2 }",
            ),
            ("main.csp", "import 'honi'; let n: Integer = boneName();"),
            ("main2.csp", "import 'honi'; let s: String = Bone { size: 1 }.weight;"),
            (
                "ok.csp",
                "import 'honi'; console.log(boneName().length + Bone { size: 2 }.weight);",
            ),
        ],
    );
    fails(&dir, "main.csp", Code::TypeMismatch);
    fails(&dir, "main2.csp", Code::TypeMismatch);
    assert_eq!(run(&dir, "ok.csp"), "6\n");
}
