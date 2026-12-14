//! メモリリークのテスト。環境とクロージャの生存数を数えて、循環が回収されることを確かめる。
//!
//! 数はスレッドごと（dumpster の `unsync` もスレッドごと）で、テストはそれぞれ別スレッドで走る。

use conspire::value::live;
use conspire::{Interp, run_source};

fn run_in(it: &mut Interp, src: &str) {
    if let Err(d) = run_source(it, src) {
        panic!("失敗しました: {}", d.render_short("test.csp"));
    }
}

/// 同じ処理を 2 回走らせ、回収後に生き残っている環境・クロージャが増えていないことを確かめる
fn assert_no_growth(setup: &str, work: &str) {
    let mut it = Interp::new("test.csp");
    it.captured = Some(String::new());
    run_in(&mut it, setup);
    run_in(&mut it, work);
    live::collect();
    let (scopes, closures) = (live::scopes(), live::closures());
    for _ in 0..3 {
        run_in(&mut it, work);
    }
    live::collect();
    assert_eq!(live::scopes(), scopes, "環境が回収されていません");
    assert_eq!(live::closures(), closures, "クロージャが回収されていません");

    // インタプリタごと捨てれば、prelude も含めて全部なくなる（collect を呼ばなくてよい）
    drop(it);
    assert_eq!(live::scopes(), 0, "インタプリタを捨てても環境が残っています");
    assert_eq!(live::closures(), 0, "インタプリタを捨ててもクロージャが残っています");
}

#[test]
fn inner_functions_are_collected() {
    // 関数の中の function：環境 → 関数 → 環境 の循環
    assert_no_growth(
        "function outer(n) { function inner(x) { x + n } inner(1) }",
        "let! i = 0; while i < 2000 { outer(i); i = i + 1; }",
    );
}

#[test]
fn returned_closures_are_collected() {
    assert_no_growth(
        "function adder(n) { x => x + n }",
        "let! i = 0; while i < 2000 { adder(i)(1); i = i + 1; }",
    );
}

#[test]
fn self_referencing_lambdas_are_collected() {
    // let で束縛したラムダが自分の名前を見る：環境 → ラムダ → 環境
    assert_no_growth(
        "function count(n) { let go = (k, acc) => if zero?(k) { acc } else { go(k - 1, acc + 1) }; go(n, 0) }",
        "let! i = 0; while i < 500 { count(5); i = i + 1; }",
    );
}

#[test]
fn closures_inside_lists_are_collected() {
    // 環境 → リスト → クロージャ → 環境
    assert_no_growth(
        "function boxed(n) { let xs = [x => length(xs) + n]; xs }",
        "let! i = 0; while i < 2000 { boxed(i); i = i + 1; }",
    );
}

#[test]
fn local_generics_are_collected() {
    // 環境 → 総称関数 → メソッド → 環境
    assert_no_growth(
        "function local(n) { generic localShow(a); method localShow(a: Integer) { a + n } localShow(1) }",
        "let! i = 0; while i < 1000 { local(i); i = i + 1; }",
    );
}

#[test]
fn memory_stays_bounded_without_explicit_collect() {
    // collect を呼ばなくても、dumpster が自動で回収するので生存数は頭打ちになる
    let mut it = Interp::new("test.csp");
    it.captured = Some(String::new());
    run_in(&mut it, "function outer(n) { function inner(x) { x + n } inner(1) }");
    run_in(&mut it, "let! i = 0; while i < 20000 { outer(i); i = i + 1; }");
    assert!(
        live::scopes() < 20000,
        "自動回収されていません（環境が {} 個生きています）",
        live::scopes()
    );
}

#[test]
fn reassigning_closures_while_collecting() {
    // 代入（RefCell を借用している最中）に古いクロージャが捨てられ、そこで自動回収が走っても壊れない
    let mut it = Interp::new("test.csp");
    it.captured = Some(String::new());
    run_in(
        &mut it,
        "let! f = x => x; let! i = 0; while i < 20000 { let n = i; f = x => x + n; i = i + 1; } console.log(f(1));",
    );
    assert_eq!(it.captured.take().unwrap(), "20000\n");
    assert!(live::closures() < 20000, "クロージャが {} 個生きています", live::closures());
}

#[test]
fn holding_a_long_list_stays_cheap() {
    // 整数だけの長いリストへの参照を何度も捨てても、毎回全要素を辿らない
    // （以前は 13 秒ほどかかった。今は 1 秒もかからない）
    let mut it = Interp::new("test.csp");
    it.captured = Some(String::new());
    let start = std::time::Instant::now();
    run_in(
        &mut it,
        "let! xs = [0]; let! i = 0; while i < 17 { xs = xs + xs; i = i + 1; }
         let! j = 0; while j < 40000 { length(xs); j = j + 1; }
         console.log(length(xs));",
    );
    assert_eq!(it.captured.take().unwrap(), "131072\n");
    let elapsed = start.elapsed();
    assert!(elapsed.as_secs() < 5, "遅すぎます: {:?}", elapsed);
}

#[test]
fn closures_after_many_integers_are_still_traced() {
    // Gc を含む最初の要素より前を飛ばしても、後ろのクロージャはちゃんと辿る
    assert_no_growth(
        "function tail(n) { let xs = [1, 2, 3, x => length(xs) + n]; xs }",
        "let! i = 0; while i < 2000 { tail(i); i = i + 1; }",
    );
}

#[test]
fn modules_are_freed_with_the_interpreter() {
    // import したモジュールの環境と、モジュールをまたいでメソッドを足した総称関数も、インタプリタと一緒に消える
    let dir = std::env::temp_dir().join(format!("conspire-gc-modules-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a.csp"),
        "export record A { x: Integer }\nexport method area(a: A) { a.x }\nexport function mk(n) { function inner() { n } inner }",
    )
    .unwrap();
    std::fs::write(dir.join("b.csp"), "import 'a' { area };\nexport record B { y: Integer }\nexport method area(b: B) { b.y }").unwrap();
    let main = dir.join("main.csp");
    let mut it = Interp::new(main.to_str().unwrap());
    it.captured = Some(String::new());
    run_in(
        &mut it,
        "import 'a';\nimport 'b';\nlet f = mk(1);\nconsole.log(area(A { x: 1 }) + area(B { y: 2 }) + f());",
    );
    assert_eq!(it.captured.as_deref(), Some("4\n"));
    drop(it);
    assert_eq!(live::scopes(), 0, "インタプリタを捨ててもモジュールの環境が残っています");
    assert_eq!(live::closures(), 0, "インタプリタを捨ててもクロージャが残っています");
}
