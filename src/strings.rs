//! 文字列ライブラリ：考え方は SRFI 152（と SRFI 13 / 130 / 135）、名前は JS の `String`。
//!
//! - 文字列は**不変**。書き換える関数（`string-set!` など）は無く、どの関数も新しい文字列を返す
//! - 添字と長さは**コードポイント**で数える（JS の UTF-16 ではない）。`'🍣'.length` は 1
//! - 添字は SRFI と同じく**範囲を確かめる**。`0 <= 添字 <= 長さ` を外れたら実行時エラー。
//!   負の添字で後ろから数えるのは `at` だけ（JS でもそのための関数）
//! - **見つからないときは `void`**（JS の `-1` ではない）。戻り値の型は `Integer | void` なので、
//!   静的検査が `is void` での確認を求める
//! - 述語は `?` で終わる（`startsWith?`、`includes?`）。文字を受け取る関数には一文字の文字列を渡す
//!
//! 戻り値の型は `add_typed` で付けておき、静的検査が使う。

use crate::builtins::{add_typed, err};
use crate::interp::{Interp, R};
use crate::value::*;
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive};

fn s(v: &Value) -> &str {
    match v {
        Value::Str(s) => s,
        _ => unreachable!(),
    }
}

fn int(v: &Value) -> &BigInt {
    match v {
        Value::Int(n) => n,
        _ => unreachable!(),
    }
}

/// コードポイントで数えた長さ。`is_ascii` も全体を走査するので、ASCII でも O(n)
/// （`Value::Str` は長さも ASCII かどうかも覚えていない。要るようになったらキャッシュする）
fn count(st: &str) -> usize {
    if st.is_ascii() { st.len() } else { st.chars().count() }
}

/// コードポイントの添字 `i`（`i <= 長さ`）をバイトの位置に直す
fn byte_of(st: &str, i: usize) -> usize {
    if st.is_ascii() {
        return i;
    }
    st.char_indices().nth(i).map(|(b, _)| b).unwrap_or(st.len())
}

/// バイトの位置をコードポイントの添字に直す
fn char_of(st: &str, b: usize) -> usize {
    if st.is_ascii() { b } else { st[..b].chars().count() }
}

/// 添字を受け取る。`0 <= i <= 長さ` でなければエラー（SRFI と同じく範囲を確かめる）
fn index(v: &Value, len: usize, what: &str, line: u32) -> R<usize> {
    let n = int(v);
    match n.to_usize() {
        Some(i) if i <= len => Ok(i),
        _ => err(format!("{} {} は範囲外です（長さ {}）", what, n, len), line),
    }
}

/// 長さや回数を受け取る。負ならエラー
fn amount(v: &Value, what: &str, line: u32) -> R<usize> {
    let n = int(v);
    if n.is_negative() {
        return err(format!("{} は 0 以上にしてください（{} でした）", what, n), line);
    }
    n.to_usize()
        .ok_or_else(|| crate::diag::Diagnostic::runtime(format!("{} が大きすぎます", what), line))
}

/// 一文字を述語に渡す。Boolean 以外が返ったらエラー
fn test(it: &mut Interp, f: &Value, c: char, what: &str, line: u32) -> R<bool> {
    match it.apply(f.clone(), vec![Value::str(c.encode_utf8(&mut [0; 4]))], line)? {
        Value::Bool(b) => Ok(b),
        _ => err(format!("{} の関数は Boolean を返してください", what), line),
    }
}

fn char_list(st: &str) -> Value {
    Value::list(st.chars().map(|c| Value::str(c.encode_utf8(&mut [0; 4]))).collect())
}

fn found(i: Option<usize>) -> Value {
    match i {
        Some(i) => Value::Int(i.into()),
        None => Value::Void,
    }
}

fn index_of(st: &str, t: &str, from: usize) -> Option<usize> {
    let b = byte_of(st, from);
    st[b..].find(t).map(|p| char_of(st, b + p))
}

/// 位置 `from` 以前に始まる最後の `t`
fn last_index_of(st: &str, t: &str, from: usize) -> Option<usize> {
    let mut end = (byte_of(st, from) + t.len()).min(st.len());
    while !st.is_char_boundary(end) {
        end -= 1;
    }
    st[..end].rfind(t).map(|p| char_of(st, p))
}

fn pad(a: &[Value], line: u32, at_start: bool) -> R<Value> {
    let st = s(&a[0]);
    let target = amount(&a[1], "長さ", line)?;
    let fill = if a.len() > 2 { s(&a[2]) } else { " " };
    let len = count(st);
    if target <= len || fill.is_empty() {
        return Ok(a[0].clone());
    }
    // 結果のバイト数で比べる（`repeat` と同じ上限）。埋める文字は多バイトかもしれないので最大の幅で見積もる
    let width = fill.chars().map(char::len_utf8).max().unwrap_or(1);
    if (target - len).saturating_mul(width).saturating_add(st.len()) > 1 << 30 {
        return err("padStart / padEnd の結果が大きすぎます", line);
    }
    let p: String = fill.chars().cycle().take(target - len).collect();
    Ok(Value::str(&if at_start { p + st } else { format!("{}{}", st, p) }))
}

/// 述語に当てはまる文字を端から落とす。`start` / `end` で落とす側を選ぶ
fn trim_by(it: &mut Interp, a: &[Value], line: u32, start: bool, end: bool, what: &str) -> R<Value> {
    let st = s(&a[0]);
    if a.len() == 1 {
        return Ok(Value::str(match (start, end) {
            (true, true) => st.trim(),
            (true, false) => st.trim_start(),
            _ => st.trim_end(),
        }));
    }
    let cs: Vec<char> = st.chars().collect();
    let mut i = 0;
    let mut j = cs.len();
    if start {
        while i < j && test(it, &a[1], cs[i], what, line)? {
            i += 1;
        }
    }
    if end {
        while j > i && test(it, &a[1], cs[j - 1], what, line)? {
            j -= 1;
        }
    }
    Ok(Value::str(&cs[i..j].iter().collect::<String>()))
}

pub fn install(it: &mut Interp) {
    let ty = &it.types;
    let t = |x: &std::rc::Rc<TypeInfo>| Spec::Instance(x.clone());
    let (string, integer, boolean, list, function, any) = (
        t(&ty.string),
        t(&ty.integer),
        t(&ty.boolean),
        t(&ty.list),
        t(&ty.function),
        Spec::Any,
    );
    let string_type = Spec::TypeOf(ty.string.clone());
    let void = Spec::Void;

    // 戻り値の型
    let r_str = Some(vec![string.clone()]);
    let r_int = Some(vec![integer.clone()]);
    let r_bool = Some(vec![boolean.clone()]);
    let r_list = Some(vec![list.clone()]);
    let r_int_or_void = Some(vec![integer.clone(), void.clone()]);
    let r_str_or_void = Some(vec![string.clone(), void.clone()]);
    let r_void = Some(vec![void.clone()]);

    let st = || string.clone();
    let i = || integer.clone();
    let f = || function.clone();

    // ---- 長さと一文字（SRFI: string-length / string-null? / string-ref）
    add_typed(it, "length", vec![st()], false, r_int.clone(), |_, a, _| {
        Ok(Value::Int(count(s(&a[0])).into()))
    });
    add_typed(it, "empty?", vec![st()], false, r_bool.clone(), |_, a, _| {
        Ok(Value::Bool(s(&a[0]).is_empty()))
    });
    // `at` は JS と同じく負の添字で後ろから数え、範囲外は void
    add_typed(it, "at", vec![st(), i()], false, r_str_or_void.clone(), |_, a, _| {
        let st = s(&a[0]);
        let len = count(st) as i64;
        let k = match int(&a[1]).to_i64() {
            Some(k) if k < 0 => k + len,
            Some(k) => k,
            None => return Ok(Value::Void),
        };
        if k < 0 || k >= len {
            return Ok(Value::Void);
        }
        Ok(st
            .chars()
            .nth(k as usize)
            .map(|c| Value::str(&c.to_string()))
            .unwrap_or(Value::Void))
    });
    add_typed(
        it,
        "codePointAt",
        vec![st(), i()],
        false,
        r_int_or_void.clone(),
        |_, a, _| {
            Ok(match int(&a[1]).to_usize().and_then(|k| s(&a[0]).chars().nth(k)) {
                Some(c) => Value::Int((c as u32).into()),
                None => Value::Void,
            })
        },
    );
    // String.fromCodePoint(0x3042, ...)
    add_typed(
        it,
        "fromCodePoint",
        vec![string_type],
        true,
        r_str.clone(),
        |it, a, line| {
            let mut out = String::new();
            for v in &a[1..] {
                let c = match v {
                    Value::Int(n) => n.to_u32().and_then(char::from_u32),
                    other => {
                        return err(
                            format!(
                                "fromCodePoint には Integer を渡してください（{} でした）",
                                it.type_of(other).name
                            ),
                            line,
                        );
                    }
                };
                match c {
                    Some(c) => out.push(c),
                    None => return err(format!("{} はコードポイントではありません", v.display()), line),
                }
            }
            Ok(Value::str(&out))
        },
    );
    // SRFI: string->list（一文字の文字列のリスト）
    add_typed(it, "chars", vec![st()], false, r_list.clone(), |_, a, _| {
        Ok(char_list(s(&a[0])))
    });
    add_typed(it, "codePoints", vec![st()], false, r_list.clone(), |_, a, _| {
        Ok(Value::list(
            s(&a[0]).chars().map(|c| Value::Int((c as u32).into())).collect(),
        ))
    });

    // ---- 部分文字列（SRFI: substring / string-take / string-drop ...）
    add_typed(it, "slice", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        let st = s(&a[0]);
        let from = index(&a[1], count(st), "添字", line)?;
        Ok(Value::str(&st[byte_of(st, from)..]))
    });
    add_typed(it, "slice", vec![st(), i(), i()], false, r_str.clone(), |_, a, line| {
        let st = s(&a[0]);
        let len = count(st);
        let from = index(&a[1], len, "添字", line)?;
        let to = index(&a[2], len, "添字", line)?;
        if from > to {
            return err(format!("slice の始まり {} が終わり {} より後ろです", from, to), line);
        }
        Ok(Value::str(&st[byte_of(st, from)..byte_of(st, to)]))
    });
    add_typed(it, "take", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        let st = s(&a[0]);
        let n = index(&a[1], count(st), "文字数", line)?;
        Ok(Value::str(&st[..byte_of(st, n)]))
    });
    add_typed(it, "drop", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        let st = s(&a[0]);
        let n = index(&a[1], count(st), "文字数", line)?;
        Ok(Value::str(&st[byte_of(st, n)..]))
    });
    add_typed(it, "takeRight", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        let st = s(&a[0]);
        let len = count(st);
        let n = index(&a[1], len, "文字数", line)?;
        Ok(Value::str(&st[byte_of(st, len - n)..]))
    });
    add_typed(it, "dropRight", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        let st = s(&a[0]);
        let len = count(st);
        let n = index(&a[1], len, "文字数", line)?;
        Ok(Value::str(&st[..byte_of(st, len - n)]))
    });

    // ---- 探す（SRFI: string-search-forward / string-index / string-contains）
    // 見つからなければ void
    add_typed(
        it,
        "indexOf",
        vec![st(), st()],
        false,
        r_int_or_void.clone(),
        |_, a, _| Ok(found(index_of(s(&a[0]), s(&a[1]), 0))),
    );
    add_typed(
        it,
        "indexOf",
        vec![st(), st(), i()],
        false,
        r_int_or_void.clone(),
        |_, a, line| {
            let st = s(&a[0]);
            let from = index(&a[2], count(st), "開始位置", line)?;
            Ok(found(index_of(st, s(&a[1]), from)))
        },
    );
    add_typed(
        it,
        "lastIndexOf",
        vec![st(), st()],
        false,
        r_int_or_void.clone(),
        |_, a, _| {
            let st = s(&a[0]);
            Ok(found(last_index_of(st, s(&a[1]), count(st))))
        },
    );
    add_typed(
        it,
        "lastIndexOf",
        vec![st(), st(), i()],
        false,
        r_int_or_void.clone(),
        |_, a, line| {
            let st = s(&a[0]);
            let from = index(&a[2], count(st), "開始位置", line)?;
            Ok(found(last_index_of(st, s(&a[1]), from)))
        },
    );
    add_typed(it, "includes?", vec![st(), st()], false, r_bool.clone(), |_, a, _| {
        Ok(Value::Bool(s(&a[0]).contains(s(&a[1]))))
    });
    add_typed(
        it,
        "includes?",
        vec![st(), st(), i()],
        false,
        r_bool.clone(),
        |_, a, line| {
            let st = s(&a[0]);
            let from = index(&a[2], count(st), "開始位置", line)?;
            Ok(Value::Bool(index_of(st, s(&a[1]), from).is_some()))
        },
    );
    // `contains?` は前からある名前。リストの `contains?` と揃う
    add_typed(it, "contains?", vec![st(), st()], false, r_bool.clone(), |_, a, _| {
        Ok(Value::Bool(s(&a[0]).contains(s(&a[1]))))
    });
    add_typed(it, "startsWith?", vec![st(), st()], false, r_bool.clone(), |_, a, _| {
        Ok(Value::Bool(s(&a[0]).starts_with(s(&a[1]))))
    });
    add_typed(
        it,
        "startsWith?",
        vec![st(), st(), i()],
        false,
        r_bool.clone(),
        |_, a, line| {
            let st = s(&a[0]);
            let pos = index(&a[2], count(st), "位置", line)?;
            Ok(Value::Bool(st[byte_of(st, pos)..].starts_with(s(&a[1]))))
        },
    );
    add_typed(it, "endsWith?", vec![st(), st()], false, r_bool.clone(), |_, a, _| {
        Ok(Value::Bool(s(&a[0]).ends_with(s(&a[1]))))
    });
    add_typed(
        it,
        "endsWith?",
        vec![st(), st(), i()],
        false,
        r_bool.clone(),
        |_, a, line| {
            let st = s(&a[0]);
            let end = index(&a[2], count(st), "位置", line)?;
            Ok(Value::Bool(st[..byte_of(st, end)].ends_with(s(&a[1]))))
        },
    );

    // ---- 述語で探す・数える（SRFI: string-index / string-index-right / string-count / string-any / string-every）
    add_typed(
        it,
        "findIndex",
        vec![st(), f()],
        false,
        r_int_or_void.clone(),
        |it, a, line| {
            for (k, c) in s(&a[0]).chars().enumerate() {
                if test(it, &a[1], c, "findIndex", line)? {
                    return Ok(Value::Int(k.into()));
                }
            }
            Ok(Value::Void)
        },
    );
    add_typed(
        it,
        "findIndex",
        vec![st(), f(), i()],
        false,
        r_int_or_void.clone(),
        |it, a, line| {
            let st = s(&a[0]);
            let from = index(&a[2], count(st), "開始位置", line)?;
            for (k, c) in st.chars().enumerate().skip(from) {
                if test(it, &a[1], c, "findIndex", line)? {
                    return Ok(Value::Int(k.into()));
                }
            }
            Ok(Value::Void)
        },
    );
    add_typed(
        it,
        "findLastIndex",
        vec![st(), f()],
        false,
        r_int_or_void.clone(),
        |it, a, line| {
            let cs: Vec<char> = s(&a[0]).chars().collect();
            for k in (0..cs.len()).rev() {
                if test(it, &a[1], cs[k], "findLastIndex", line)? {
                    return Ok(Value::Int(k.into()));
                }
            }
            Ok(Value::Void)
        },
    );
    add_typed(
        it,
        "find",
        vec![st(), f()],
        false,
        r_str_or_void.clone(),
        |it, a, line| {
            for c in s(&a[0]).chars() {
                if test(it, &a[1], c, "find", line)? {
                    return Ok(Value::str(&c.to_string()));
                }
            }
            Ok(Value::Void)
        },
    );
    add_typed(it, "count", vec![st(), f()], false, r_int.clone(), |it, a, line| {
        let mut n = 0usize;
        for c in s(&a[0]).chars() {
            if test(it, &a[1], c, "count", line)? {
                n += 1;
            }
        }
        Ok(Value::Int(n.into()))
    });
    add_typed(it, "any?", vec![st(), f()], false, r_bool.clone(), |it, a, line| {
        for c in s(&a[0]).chars() {
            if test(it, &a[1], c, "any?", line)? {
                return Ok(Value::Bool(true));
            }
        }
        Ok(Value::Bool(false))
    });
    add_typed(it, "all?", vec![st(), f()], false, r_bool.clone(), |it, a, line| {
        for c in s(&a[0]).chars() {
            if !test(it, &a[1], c, "all?", line)? {
                return Ok(Value::Bool(false));
            }
        }
        Ok(Value::Bool(true))
    });

    // ---- 一文字ずつ（SRFI: string-map / string-for-each / string-filter / string-fold）
    // map の関数は文字列を返す（一文字でなくてもよい）
    add_typed(it, "map", vec![st(), f()], false, r_str.clone(), |it, a, line| {
        let mut out = String::new();
        for c in s(&a[0]).chars() {
            match it.apply(a[1].clone(), vec![Value::str(&c.to_string())], line)? {
                Value::Str(x) => out.push_str(&x),
                other => {
                    return err(
                        format!(
                            "文字列の map の関数は String を返してください（{} でした）",
                            it.type_of(&other).name
                        ),
                        line,
                    );
                }
            }
        }
        Ok(Value::str(&out))
    });
    add_typed(it, "filter", vec![st(), f()], false, r_str.clone(), |it, a, line| {
        let mut out = String::new();
        for c in s(&a[0]).chars() {
            if test(it, &a[1], c, "filter", line)? {
                out.push(c);
            }
        }
        Ok(Value::str(&out))
    });
    add_typed(it, "forEach", vec![st(), f()], false, r_void, |it, a, line| {
        for c in s(&a[0]).chars() {
            it.apply(a[1].clone(), vec![Value::str(&c.to_string())], line)?;
        }
        Ok(Value::Void)
    });
    add_typed(it, "reduce", vec![st(), any, f()], false, None, |it, a, line| {
        let mut acc = a[1].clone();
        for c in s(&a[0]).chars() {
            acc = it.apply(a[2].clone(), vec![acc, Value::str(&c.to_string())], line)?;
        }
        Ok(acc)
    });

    // ---- 作る（SRFI: string-append / string-pad / string-trim ...）
    add_typed(it, "concat", vec![st()], true, r_str.clone(), |it, a, line| {
        let mut out = s(&a[0]).to_string();
        for (k, v) in a[1..].iter().enumerate() {
            match v {
                Value::Str(x) => out.push_str(x),
                other => {
                    return err(
                        format!(
                            "concat には String だけを渡してください（{} 番目が {} でした）",
                            k + 1,
                            it.type_of(other).name
                        ),
                        line,
                    );
                }
            }
        }
        Ok(Value::str(&out))
    });
    add_typed(it, "repeat", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        let n = amount(&a[1], "回数", line)?;
        let st = s(&a[0]);
        if st.len().saturating_mul(n) > 1 << 30 {
            return err("repeat の結果が大きすぎます", line);
        }
        Ok(Value::str(&st.repeat(n)))
    });
    // JS と同じく、元の文字列の方が長ければそのまま返す（SRFI の string-pad のように切り詰めない）
    add_typed(it, "padStart", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        pad(a, line, true)
    });
    add_typed(
        it,
        "padStart",
        vec![st(), i(), st()],
        false,
        r_str.clone(),
        |_, a, line| pad(a, line, true),
    );
    add_typed(it, "padEnd", vec![st(), i()], false, r_str.clone(), |_, a, line| {
        pad(a, line, false)
    });
    add_typed(
        it,
        "padEnd",
        vec![st(), i(), st()],
        false,
        r_str.clone(),
        |_, a, line| pad(a, line, false),
    );
    // 引数がなければ空白を、述語を渡せばそれに当てはまる文字を落とす（SRFI の string-trim と同じ）
    let trims: [(&str, NativeFn); 3] = [
        ("trim", |it, a, line| trim_by(it, a, line, true, true, "trim")),
        ("trimStart", |it, a, line| {
            trim_by(it, a, line, true, false, "trimStart")
        }),
        ("trimEnd", |it, a, line| trim_by(it, a, line, false, true, "trimEnd")),
    ];
    for (name, imp) in trims {
        add_typed(it, name, vec![st()], false, r_str.clone(), imp);
        add_typed(it, name, vec![st(), f()], false, r_str.clone(), imp);
    }
    add_typed(it, "toUpperCase", vec![st()], false, r_str.clone(), |_, a, _| {
        Ok(Value::str(&s(&a[0]).to_uppercase()))
    });
    add_typed(it, "toLowerCase", vec![st()], false, r_str.clone(), |_, a, _| {
        Ok(Value::str(&s(&a[0]).to_lowercase()))
    });
    add_typed(it, "reverse", vec![st()], false, r_str.clone(), |_, a, _| {
        Ok(Value::str(&s(&a[0]).chars().rev().collect::<String>()))
    });

    // ---- 置き換える（JS と同じく replace は最初の一つ、replaceAll は全部）
    add_typed(
        it,
        "replace",
        vec![st(), st(), st()],
        false,
        r_str.clone(),
        |_, a, _| Ok(Value::str(&s(&a[0]).replacen(s(&a[1]), s(&a[2]), 1))),
    );
    add_typed(
        it,
        "replaceAll",
        vec![st(), st(), st()],
        false,
        r_str.clone(),
        |_, a, _| Ok(Value::str(&s(&a[0]).replace(s(&a[1]), s(&a[2])))),
    );

    // ---- 分ける
    add_typed(it, "split", vec![st(), st()], false, r_list.clone(), |_, a, _| {
        let sep = s(&a[1]);
        Ok(if sep.is_empty() {
            char_list(s(&a[0]))
        } else {
            Value::list(s(&a[0]).split(sep).map(Value::str).collect())
        })
    });
    add_typed(it, "lines", vec![st()], false, r_list, |_, a, _| {
        Ok(Value::list(s(&a[0]).lines().map(Value::str).collect()))
    });
}
