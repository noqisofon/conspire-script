//! dossier（examples/dossier/）の HTML エスケープと最小記法のテスト。
//!
//! テストのコードを examples/dossier/ に置いたものとして、`import 'dossier';` してから実行する。
//! 静的検査も通ること（`run_capture_in` は検査つき）を合わせて確かめる。

use conspire::{run_capture_in, run_file_capture};

fn run(src: &str) -> String {
    let all = format!("import 'dossier';\n{}", src);
    match run_capture_in("examples/dossier/test.csp", &all) {
        Ok(out) => out,
        Err(d) => panic!("失敗しました: {}", d.render_short("test.csp")),
    }
}

/// ConspireScript の文字列リテラルにする（' と \ と改行を逃がす）
fn lit(s: &str) -> String {
    format!(
        "'{}'",
        s.replace('\\', "\\\\").replace('\'', "\\'").replace('\n', "\\n")
    )
}

fn wiki(src: &str) -> String {
    let out = run(&format!("console.log(wikiToHtml({}));", lit(src)));
    out.strip_suffix('\n').unwrap().to_string()
}

// ---------------------------------------------------------------- HTML

#[test]
fn escape_html_replaces_the_five_characters() {
    assert_eq!(
        run(r#"console.log(escapeHtml('<a href="x" title=\'y\'>Tom & Jerry</a>'));"#),
        "&lt;a href=&quot;x&quot; title=&#39;y&#39;&gt;Tom &amp; Jerry&lt;/a&gt;\n"
    );
    // 二重に逃がさない（& から先に置き換える、の誤りがないこと）
    assert_eq!(run("console.log(escapeHtml('&lt;'));"), "&amp;lt;\n");
    assert_eq!(
        run("console.log(escapeHtml('ぴよ🍣'), escapeHtml('').empty?);"),
        "ぴよ🍣 true\n"
    );
}

#[test]
fn percent_encode_uses_utf8_and_keeps_unreserved() {
    assert_eq!(run("console.log(percentEncode('AZaz09-._~'));"), "AZaz09-._~\n");
    // 1〜4 バイトの UTF-8
    assert_eq!(
        run("console.log(percentEncode(' é'), percentEncode('ぴ'), percentEncode('🍣'));"),
        "%20%C3%A9 %E3%81%B4 %F0%9F%8D%A3\n"
    );
    // encodeURIComponent が残す ! ' ( ) * も符号化する。/ ? # & も
    assert_eq!(
        run("console.log(percentEncode(\"!'()*/?#&\"));"),
        "%21%27%28%29%2A%2F%3F%23%26\n"
    );
}

// ---------------------------------------------------------------- 行ごと

#[test]
fn headings() {
    assert_eq!(wiki("# 一\n## 二\n### 三"), "<h1>一</h1>\n<h2>二</h2>\n<h3>三</h3>");
    // # の後ろに空白が無い、4 段以上、# だけ、は段落
    assert_eq!(wiki("#一"), "<p>#一</p>");
    assert_eq!(wiki("#### 四"), "<p>#### 四</p>");
    assert_eq!(wiki("#"), "<p>#</p>");
    // 見出しの中も行の中の記法が効く
    assert_eq!(
        wiki("## [[A]] **b**"),
        "<h2><a href=\"/wiki/A\">A</a> <strong>b</strong></h2>"
    );
}

#[test]
fn paragraphs_are_separated_by_blank_lines() {
    assert_eq!(
        wiki("一行目\n  二行目  \n\n\n三行目"),
        "<p>一行目\n二行目</p>\n<p>三行目</p>"
    );
    // 見出しや項目は段落を切る
    assert_eq!(wiki("前\n# 見\n後"), "<p>前</p>\n<h1>見</h1>\n<p>後</p>");
    assert_eq!(wiki(""), "");
    assert_eq!(wiki("\n \n"), "");
}

#[test]
fn lists() {
    assert_eq!(wiki("- a\n- b"), "<ul>\n<li>a</li>\n<li>b</li>\n</ul>");
    // 段落・空行で切れる
    assert_eq!(
        wiki("前\n- a\n後\n\n- b"),
        "<p>前</p>\n<ul>\n<li>a</li>\n</ul>\n<p>後</p>\n<ul>\n<li>b</li>\n</ul>"
    );
    // - の後ろに空白が無いものは項目でない
    assert_eq!(wiki("-a"), "<p>-a</p>");
}

#[test]
fn windows_line_endings() {
    assert_eq!(wiki("# 見\r\n本文\r\n"), "<h1>見</h1>\n<p>本文</p>");
}

// ---------------------------------------------------------------- 行の中

#[test]
fn links() {
    assert_eq!(
        wiki("[[事件簿]]"),
        "<p><a href=\"/wiki/%E4%BA%8B%E4%BB%B6%E7%B0%BF\">事件簿</a></p>"
    );
    assert_eq!(wiki("[[ A b | 表示 ]]"), "<p><a href=\"/wiki/A%20b\">表示</a></p>");
    // 表示が空なら名前を出す
    assert_eq!(wiki("[[A|]]"), "<p><a href=\"/wiki/A\">A</a></p>");
    // 名前も表示も逃がす。表示の中の記法は効かない
    assert_eq!(
        wiki("[[<x>|**\"y\"**]]"),
        "<p><a href=\"/wiki/%3Cx%3E\">**&quot;y&quot;**</a></p>"
    );
    // 前置きを変える（前置きも属性値として逃がす）
    assert_eq!(
        run("console.log(wikiToHtml('[[A]]', '/p?x=1&page='));"),
        "<p><a href=\"/p?x=1&amp;page=A\">A</a></p>\n"
    );
}

#[test]
fn strong() {
    assert_eq!(
        wiki("a **b** c **d**"),
        "<p>a <strong>b</strong> c <strong>d</strong></p>"
    );
    assert_eq!(
        wiki("**[[A]] & b**"),
        "<p><strong><a href=\"/wiki/A\">A</a> &amp; b</strong></p>"
    );
}

#[test]
fn unclosed_or_empty_markers_are_literal() {
    assert_eq!(wiki("[[A"), "<p>[[A</p>");
    assert_eq!(wiki("**a"), "<p>**a</p>");
    assert_eq!(wiki("[[]] [[ ]] ****"), "<p>[[]] [[ ]] ****</p>");
    // [[ の中に [[ があれば、外側の [[ は文字
    assert_eq!(wiki("[[a [[B]]"), "<p>[[a <a href=\"/wiki/B\">B</a></p>");
}

#[test]
fn raw_html_is_escaped() {
    assert_eq!(
        wiki("<script>alert('x')</script>"),
        "<p>&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;</p>"
    );
    assert_eq!(wiki("# <b>&"), "<h1>&lt;b&gt;&amp;</h1>");
}

#[test]
fn long_lines_do_not_overflow() {
    // 行の中は末尾呼び出しで読むので、記法がたくさんあってもスタックは伸びない
    assert_eq!(
        run("console.log(wikiToHtml('[[a]] '.repeat(5000)).length);"),
        format!(
            "{}\n",
            "<p>".len() + "<a href=\"/wiki/a\">a</a> ".len() * 4999 + "<a href=\"/wiki/a\">a</a>".len() + "</p>".len()
        )
    );
}

#[test]
fn only_exported_names_are_visible() {
    // 下請けの関数（inline など）は export していないので見えない
    let all = "import 'dossier';\nconsole.log(inlineHtml('a', '/'));";
    assert!(run_capture_in("examples/dossier/test.csp", all).is_err());
    // 名前を絞ると、絞った名前だけが見える
    let all = "import 'dossier' { escapeHtml };\nconsole.log(escapeHtml('<'));";
    assert_eq!(run_capture_in("examples/dossier/test.csp", all).unwrap(), "&lt;\n");
    let all = "import 'dossier' { escapeHtml };\nconsole.log(wikiToHtml('a'));";
    assert!(run_capture_in("examples/dossier/test.csp", all).is_err());
}

#[test]
fn demo_page() {
    let out = match run_file_capture("examples/dossier/demo.csp") {
        Ok(out) => out,
        Err(d) => panic!("失敗しました: {}", d.render_short("demo.csp")),
    };
    assert!(
        out.starts_with("<h1>ぴよの調書</h1>\n<p>ぴよは <strong>壁</strong> にぶつかった。\n"),
        "{}",
        out
    );
    assert!(
        out.contains("<li><strong><a href=\"/wiki/%E7%9B%AE%E6%92%83%E8%80%85\">目撃証言</a></strong></li>\n</ul>\n"),
        "{}",
        out
    );
}

#[test]
fn links_without_a_page_name_are_literal() {
    // ページ名の側だけが空でも、見えないリンクや /wiki/ へのリンクにしない
    assert_eq!(wiki("[[|表示]]"), "<p>[[|表示]]</p>");
    assert_eq!(wiki("[[ |x]]"), "<p>[[ |x]]</p>");
    assert_eq!(wiki("[[|]]"), "<p>[[|]]</p>");
    // . と .. はブラウザがパスの一区切りとして解決してしまう
    assert_eq!(wiki("[[.]] [[..|上]]"), "<p>[[.]] [[..|上]]</p>");
    // . を含むだけの名前は使える
    assert_eq!(
        wiki("[[...]] [[a.b]]"),
        "<p><a href=\"/wiki/...\">...</a> <a href=\"/wiki/a.b\">a.b</a></p>"
    );
}

#[test]
fn strong_does_not_close_inside_a_link() {
    assert_eq!(
        wiki("**[[2**8]]**"),
        "<p><strong><a href=\"/wiki/2%2A%2A8\">2**8</a></strong></p>"
    );
    // 読めないリンクの中の ** は数える
    assert_eq!(wiki("**[[a** b"), "<p><strong>[[a</strong> b</p>");
    assert_eq!(wiki("**a [[|x**]] b**"), "<p><strong>a [[|x</strong>]] b**</p>");
}
