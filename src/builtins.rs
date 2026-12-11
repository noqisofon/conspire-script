//! prelude：どのファイルにも暗黙に import される標準の型と総称関数。
//!
//! 組み込みの関数もほとんどが普通の総称関数なので、利用者が
//! `method length(x: Piyo) { ... }` のように後から足せる。

use crate::ast::Qualifier;
use crate::diag::Diagnostic;
use crate::interp::{Interp, R};
use crate::value::*;
use num_bigint::BigInt;
use num_integer::Integer as _;
use num_rational::BigRational;
use num_traits::{One, Pow, Signed, ToPrimitive, Zero};
use std::rc::Rc;

fn add(it: &mut Interp, name: &str, specs: Vec<Spec>, variadic: bool, f: NativeFn) {
    let g = match it.prelude.vars.borrow().get(name).map(|b| b.value.clone()) {
        Some(Value::Generic(g)) => Some(g),
        _ => None,
    };
    let g = g.unwrap_or_else(|| {
        let g = Rc::new(Generic {
            name: name.to_string(),
            methods: Default::default(),
            pure: false,
            line: 0,
        });
        it.prelude.define(name, Value::Generic(g.clone()), false);
        g
    });
    g.methods.borrow_mut().push(Method {
        specs,
        variadic,
        qualifier: Qualifier::Primary,
        imp: Imp::Native(f),
        line: 0,
    });
}

fn err<T>(msg: impl Into<String>, line: u32) -> R<T> {
    Err(Diagnostic::runtime(msg, line))
}

fn int(v: &Value) -> &BigInt {
    match v {
        Value::Int(n) => n,
        _ => unreachable!(),
    }
}
fn s(v: &Value) -> &str {
    match v {
        Value::Str(s) => s,
        _ => unreachable!(),
    }
}
fn list(v: &Value) -> &Rc<Vec<Value>> {
    match v {
        Value::List(xs) => xs,
        _ => unreachable!(),
    }
}
fn list_of(xs: Vec<Value>) -> Value {
    Value::List(Rc::new(xs))
}
fn truthy(v: Value, what: &str, line: u32) -> R<bool> {
    match v {
        Value::Bool(b) => Ok(b),
        _ => err(format!("{} は Boolean を返してください", what), line),
    }
}

// ------------------------------------------------------------------ equality

fn num_eqv(a: &Value, b: &Value) -> Option<bool> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(x == y),
        (Value::Rat(x), Value::Rat(y)) => Some(x == y),
        (Value::Float(x), Value::Float(y)) => Some(x == y),
        (Value::Int(_) | Value::Rat(_) | Value::Float(_), Value::Int(_) | Value::Rat(_) | Value::Float(_)) => {
            Some(false)
        }
        _ => None,
    }
}

/// `eq?`：同じものか。不変な値（数・文字列・真偽値・void）は値で比べる。
pub fn eq(a: &Value, b: &Value) -> bool {
    if let Some(r) = num_eqv(a, b) {
        return r;
    }
    match (a, b) {
        (Value::Void, Value::Void) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::List(x), Value::List(y)) => Rc::ptr_eq(x, y) || (x.is_empty() && y.is_empty()),
        (Value::Record(x), Value::Record(y)) => Rc::ptr_eq(x, y),
        (Value::Type(x), Value::Type(y)) => Rc::ptr_eq(x, y),
        (Value::Closure(x), Value::Closure(y)) => Rc::ptr_eq(x, y),
        (Value::Generic(x), Value::Generic(y)) => Rc::ptr_eq(x, y),
        (Value::Native(x, _), Value::Native(y, _)) => x == y,
        (Value::Console, Value::Console) => true,
        _ => false,
    }
}

/// `equal?`：構造まで同じか
pub fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(x), Value::List(y)) => x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| equal(p, q)),
        (Value::Record(x), Value::Record(y)) => {
            Rc::ptr_eq(&x.ty, &y.ty) && x.values.iter().zip(y.values.iter()).all(|(p, q)| equal(p, q))
        }
        _ => eq(a, b),
    }
}

pub fn index(it: &mut Interp, t: &Value, i: &Value, line: u32) -> R<Value> {
    let idx = match i {
        Value::Int(n) => n,
        other => {
            return err(
                format!("添字は Integer にしてください（{} でした）", it.type_of(other).name),
                line,
            );
        }
    };
    match t {
        Value::List(xs) => match idx.to_usize().and_then(|k| xs.get(k)) {
            Some(v) => Ok(v.clone()),
            None => err(format!("添字 {} は範囲外です（長さ {}）", idx, xs.len()), line),
        },
        Value::Str(st) => match idx.to_usize().and_then(|k| st.chars().nth(k)) {
            Some(c) => Ok(Value::str(&c.to_string())),
            None => err(
                format!("添字 {} は範囲外です（長さ {}）", idx, st.chars().count()),
                line,
            ),
        },
        other => err(format!("{} に `[]` は使えません", it.type_of(other).name), line),
    }
}

pub fn install(it: &mut Interp) {
    let t = |x: &Rc<TypeInfo>| Spec::Instance(x.clone());
    let ty = &it.types;
    let (any, number, rational, integer, float, string, list_t, function, type_t, record, console) = (
        Spec::Any,
        t(&ty.number),
        t(&ty.rational),
        t(&ty.integer),
        t(&ty.float),
        t(&ty.string),
        t(&ty.list),
        t(&ty.function),
        t(&ty.type_),
        Spec::TypeOf(ty.record.clone()),
        t(&ty.console),
    );
    let integer_type = Spec::TypeOf(ty.integer.clone());
    let float_type = Spec::TypeOf(ty.float.clone());

    // 型そのもの
    for tt in [
        &ty.any,
        &ty.number,
        &ty.rational,
        &ty.integer,
        &ty.float,
        &ty.string,
        &ty.boolean,
        &ty.void,
        &ty.list,
        &ty.function,
        &ty.generic,
        &ty.type_,
        &ty.record,
    ] {
        it.prelude.define(&tt.name, Value::Type(tt.clone()), false);
    }
    // TypeScript 風の小文字の別名
    it.prelude.define("string", Value::Type(ty.string.clone()), false);
    it.prelude.define("boolean", Value::Type(ty.boolean.clone()), false);
    it.prelude.define("number", Value::Type(ty.number.clone()), false);
    it.prelude.define("console", Value::Console, false);
    it.prelude.define(
        "callNextMethod",
        Value::Native("callNextMethod", |_, _, line| {
            err("callNextMethod は method の中でだけ使えます", line)
        }),
        false,
    );

    // ---- 出力
    add(it, "log", vec![console], true, |it, args, _| {
        let line = args[1..].iter().map(|v| v.display()).collect::<Vec<_>>().join(" ");
        it.print(&line);
        Ok(Value::Void)
    });

    // ---- 比較
    add(it, "eq?", vec![any.clone(), any.clone()], false, |_, a, _| {
        Ok(Value::Bool(eq(&a[0], &a[1])))
    });
    add(it, "eqv?", vec![any.clone(), any.clone()], false, |_, a, _| {
        Ok(Value::Bool(eq(&a[0], &a[1])))
    });
    add(it, "equal?", vec![any.clone(), any.clone()], false, |_, a, _| {
        Ok(Value::Bool(equal(&a[0], &a[1])))
    });
    add(it, "void?", vec![any.clone()], false, |_, a, _| {
        Ok(Value::Bool(matches!(a[0], Value::Void)))
    });

    // ---- void と orElse
    add(it, "orElse", vec![Spec::Void, any.clone()], false, |_, a, _| {
        Ok(a[1].clone())
    });
    add(it, "orElse", vec![any.clone(), any.clone()], false, |_, a, _| {
        Ok(a[0].clone())
    });

    // ---- interrogate（M0 では import なしで使える）
    add(it, "WHAT", vec![any.clone()], false, |it, a, _| {
        Ok(Value::Type(it.type_of(&a[0])))
    });
    add(it, "WHO", vec![any.clone()], false, |it, a, _| {
        Ok(match &a[0] {
            Value::Type(t) => Value::str(&t.module),
            Value::Closure(_) | Value::Generic(_) => Value::str(&it.module.clone()),
            _ => Value::str(&it.type_of(&a[0]).module),
        })
    });
    add(it, "WHERE", vec![any.clone()], false, |it, a, _| {
        let line = match &a[0] {
            Value::Type(t) => t.line,
            Value::Closure(c) => c.line,
            Value::Generic(g) => g.line,
            _ => 0,
        };
        Ok(if line == 0 {
            Value::str("prelude")
        } else {
            Value::str(&format!("{}:{}", it.module, line))
        })
    });
    add(it, "HOW", vec![t(&it.types.generic)], false, |it, a, _| {
        let g = match &a[0] {
            Value::Generic(g) => g.clone(),
            _ => unreachable!(),
        };
        let ms = g.methods.borrow();
        let mut out = Vec::new();
        for m in ms.iter() {
            let q = match m.qualifier {
                Qualifier::Primary => "",
                Qualifier::Before => " :before",
                Qualifier::After => " :after",
                Qualifier::Around => " :around",
            };
            let mut specs: Vec<String> = m.specs.iter().map(crate::interp::spec_name).collect();
            if m.variadic {
                specs.push("...".into());
            }
            let place = if m.line == 0 {
                "prelude".to_string()
            } else {
                format!("{}:{}", it.module, m.line)
            };
            out.push(Value::str(&format!(
                "{}{}({})  @ {}",
                g.name,
                q,
                specs.join(", "),
                place
            )));
        }
        Ok(list_of(out))
    });

    // ---- 生成：new は普通の総称関数。既定ではフィールドを順に受け取る
    add(it, "new", vec![record], true, |it, a, line| {
        let t = match &a[0] {
            Value::Type(t) => t.clone(),
            _ => unreachable!(),
        };
        let fields = t.fields.clone().unwrap_or_default();
        if a.len() - 1 != fields.len() {
            return err(
                format!(
                    "`{}.new` は既定ではフィールド（{}）を順に受け取ります。{}個渡されました",
                    t.name,
                    fields.join(", "),
                    a.len() - 1
                ),
                line,
            );
        }
        let _ = it;
        Ok(Value::Record(Rc::new(Record {
            ty: t,
            values: a[1..].to_vec(),
        })))
    });

    // ---- 文字列にする
    add(it, "toString", vec![any.clone()], false, |_, a, _| {
        Ok(Value::str(&a[0].display()))
    });

    // ---- 数
    add(it, "even?", vec![integer.clone()], false, |_, a, _| {
        Ok(Value::Bool(int(&a[0]).is_even()))
    });
    add(it, "odd?", vec![integer.clone()], false, |_, a, _| {
        Ok(Value::Bool(int(&a[0]).is_odd()))
    });
    add(it, "zero?", vec![number.clone()], false, |_, a, _| {
        Ok(Value::Bool(a[0].is_zero()))
    });
    add(it, "positive?", vec![number.clone()], false, |_, a, _| {
        Ok(Value::Bool(a[0].to_f64().unwrap() > 0.0))
    });
    add(it, "negative?", vec![number.clone()], false, |_, a, _| {
        Ok(Value::Bool(a[0].to_f64().unwrap() < 0.0))
    });
    add(it, "integer?", vec![any.clone()], false, |_, a, _| {
        Ok(Value::Bool(matches!(a[0], Value::Int(_))))
    });
    add(it, "exact?", vec![number.clone()], false, |_, a, _| {
        Ok(Value::Bool(!matches!(a[0], Value::Float(_))))
    });
    add(it, "abs", vec![number.clone()], false, |_, a, _| {
        Ok(match &a[0] {
            Value::Int(n) => Value::Int(n.abs()),
            Value::Rat(r) => Value::Rat(r.abs()),
            Value::Float(f) => Value::Float(f.abs()),
            _ => unreachable!(),
        })
    });
    add(it, "numerator", vec![rational.clone()], false, |_, a, _| {
        Ok(match &a[0] {
            Value::Rat(r) => Value::Int(r.numer().clone()),
            other => other.clone(),
        })
    });
    add(it, "denominator", vec![rational.clone()], false, |_, a, _| {
        Ok(match &a[0] {
            Value::Rat(r) => Value::Int(r.denom().clone()),
            _ => Value::Int(BigInt::one()),
        })
    });
    add(it, "toFloat", vec![number.clone()], false, |_, a, _| {
        Ok(Value::Float(a[0].to_f64().unwrap()))
    });
    add(it, "toExact", vec![number.clone()], false, |_, a, line| match &a[0] {
        Value::Float(f) => match BigRational::from_float(*f) {
            Some(r) => Ok(Value::rational(r)),
            None => err("正確な数にできません", line),
        },
        other => Ok(other.clone()),
    });
    fn round_with(a: &Value, f: fn(&BigRational) -> BigRational, g: fn(f64) -> f64) -> Value {
        match a {
            Value::Int(_) => a.clone(),
            Value::Rat(r) => Value::Int(f(r).to_integer()),
            Value::Float(x) => Value::Float(g(*x)),
            _ => unreachable!(),
        }
    }
    add(it, "floor", vec![number.clone()], false, |_, a, _| {
        Ok(round_with(&a[0], |r| r.floor(), f64::floor))
    });
    add(it, "ceil", vec![number.clone()], false, |_, a, _| {
        Ok(round_with(&a[0], |r| r.ceil(), f64::ceil))
    });
    add(it, "round", vec![number.clone()], false, |_, a, _| {
        Ok(round_with(&a[0], |r| r.round(), f64::round))
    });
    add(
        it,
        "quotient",
        vec![integer.clone(), integer.clone()],
        false,
        |_, a, line| {
            if int(&a[1]).is_zero() {
                return err("0 で割りました", line);
            }
            Ok(Value::Int(int(&a[0]) / int(&a[1])))
        },
    );
    add(
        it,
        "modulo",
        vec![integer.clone(), integer.clone()],
        false,
        |_, a, line| {
            if int(&a[1]).is_zero() {
                return err("0 で割りました", line);
            }
            Ok(Value::Int(int(&a[0]).mod_floor(int(&a[1]))))
        },
    );
    add(it, "gcd", vec![integer.clone(), integer.clone()], false, |_, a, _| {
        Ok(Value::Int(int(&a[0]).gcd(int(&a[1]))))
    });
    add(
        it,
        "expt",
        vec![rational.clone(), integer.clone()],
        false,
        |_, a, line| {
            let e = int(&a[1]);
            let base = match &a[0] {
                Value::Int(n) => BigRational::from_integer(n.clone()),
                Value::Rat(r) => r.clone(),
                _ => unreachable!(),
            };
            let mag = e
                .abs()
                .to_u32()
                .ok_or_else(|| Diagnostic::runtime("指数が大きすぎます", line))?;
            let p: BigRational = Pow::pow(&base, mag);
            if e.is_negative() {
                if p.is_zero() {
                    return err("0 で割りました", line);
                }
                Ok(Value::rational(p.recip()))
            } else {
                Ok(Value::rational(p))
            }
        },
    );
    add(it, "expt", vec![number.clone(), number.clone()], false, |_, a, _| {
        Ok(Value::Float(a[0].to_f64().unwrap().powf(a[1].to_f64().unwrap())))
    });
    add(it, "sqrt", vec![number.clone()], false, |_, a, _| {
        if let Value::Int(n) = &a[0] {
            if !n.is_negative() {
                let r = n.sqrt();
                if &(&r * &r) == n {
                    return Ok(Value::Int(r));
                }
            }
        }
        Ok(Value::Float(a[0].to_f64().unwrap().sqrt()))
    });
    add(it, "max", vec![number.clone(), number.clone()], false, |it, a, line| {
        Ok(if it.compare(&a[0], &a[1], line)?.is_ge() {
            a[0].clone()
        } else {
            a[1].clone()
        })
    });
    add(it, "min", vec![number.clone(), number.clone()], false, |it, a, line| {
        Ok(if it.compare(&a[0], &a[1], line)?.is_le() {
            a[0].clone()
        } else {
            a[1].clone()
        })
    });
    add(it, "parse", vec![integer_type, string.clone()], false, |_, a, _| {
        Ok(match s(&a[1]).trim().parse::<BigInt>() {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Void,
        })
    });
    add(it, "parse", vec![float_type, string.clone()], false, |_, a, _| {
        Ok(match s(&a[1]).trim().parse::<f64>() {
            Ok(n) => Value::Float(n),
            Err(_) => Value::Void,
        })
    });
    let _ = float;

    // ---- 文字列
    add(it, "length", vec![string.clone()], false, |_, a, _| {
        Ok(Value::Int(s(&a[0]).chars().count().into()))
    });
    add(it, "empty?", vec![string.clone()], false, |_, a, _| {
        Ok(Value::Bool(s(&a[0]).is_empty()))
    });
    add(it, "trim", vec![string.clone()], false, |_, a, _| {
        Ok(Value::str(s(&a[0]).trim()))
    });
    add(it, "toUpper", vec![string.clone()], false, |_, a, _| {
        Ok(Value::str(&s(&a[0]).to_uppercase()))
    });
    add(it, "toLower", vec![string.clone()], false, |_, a, _| {
        Ok(Value::str(&s(&a[0]).to_lowercase()))
    });
    add(it, "split", vec![string.clone(), string.clone()], false, |_, a, _| {
        let sep = s(&a[1]);
        let parts: Vec<Value> = if sep.is_empty() {
            s(&a[0]).chars().map(|c| Value::str(&c.to_string())).collect()
        } else {
            s(&a[0]).split(sep).map(Value::str).collect()
        };
        Ok(list_of(parts))
    });
    add(it, "lines", vec![string.clone()], false, |_, a, _| {
        Ok(list_of(s(&a[0]).lines().map(Value::str).collect()))
    });
    add(
        it,
        "contains?",
        vec![string.clone(), string.clone()],
        false,
        |_, a, _| Ok(Value::Bool(s(&a[0]).contains(s(&a[1])))),
    );
    add(
        it,
        "startsWith?",
        vec![string.clone(), string.clone()],
        false,
        |_, a, _| Ok(Value::Bool(s(&a[0]).starts_with(s(&a[1])))),
    );
    add(
        it,
        "endsWith?",
        vec![string.clone(), string.clone()],
        false,
        |_, a, _| Ok(Value::Bool(s(&a[0]).ends_with(s(&a[1])))),
    );
    add(
        it,
        "replace",
        vec![string.clone(), string.clone(), string.clone()],
        false,
        |_, a, _| Ok(Value::str(&s(&a[0]).replace(s(&a[1]), s(&a[2])))),
    );
    add(
        it,
        "slice",
        vec![string.clone(), integer.clone(), integer.clone()],
        false,
        |_, a, _| {
            let from = int(&a[1]).to_usize().unwrap_or(0);
            let to = int(&a[2]).to_usize().unwrap_or(0);
            Ok(Value::str(
                &s(&a[0])
                    .chars()
                    .skip(from)
                    .take(to.saturating_sub(from))
                    .collect::<String>(),
            ))
        },
    );

    // ---- リスト
    add(it, "length", vec![list_t.clone()], false, |_, a, _| {
        Ok(Value::Int(list(&a[0]).len().into()))
    });
    add(it, "empty?", vec![list_t.clone()], false, |_, a, _| {
        Ok(Value::Bool(list(&a[0]).is_empty()))
    });
    add(it, "null?", vec![list_t.clone()], false, |_, a, _| {
        Ok(Value::Bool(list(&a[0]).is_empty()))
    });
    add(it, "first", vec![list_t.clone()], false, |_, a, _| {
        Ok(list(&a[0]).first().cloned().unwrap_or(Value::Void))
    });
    add(it, "last", vec![list_t.clone()], false, |_, a, _| {
        Ok(list(&a[0]).last().cloned().unwrap_or(Value::Void))
    });
    add(it, "rest", vec![list_t.clone()], false, |_, a, _| {
        Ok(list_of(list(&a[0]).iter().skip(1).cloned().collect()))
    });
    add(it, "push", vec![list_t.clone(), any.clone()], false, |_, a, _| {
        let mut v = list(&a[0]).as_ref().clone();
        v.push(a[1].clone());
        Ok(list_of(v))
    });
    add(it, "reverse", vec![list_t.clone()], false, |_, a, _| {
        Ok(list_of(list(&a[0]).iter().rev().cloned().collect()))
    });
    add(it, "join", vec![list_t.clone(), string.clone()], false, |_, a, _| {
        Ok(Value::str(
            &list(&a[0])
                .iter()
                .map(|v| v.display())
                .collect::<Vec<_>>()
                .join(s(&a[1])),
        ))
    });
    add(it, "contains?", vec![list_t.clone(), any.clone()], false, |_, a, _| {
        Ok(Value::Bool(list(&a[0]).iter().any(|x| equal(x, &a[1]))))
    });
    add(it, "sort", vec![list_t.clone()], false, |it, a, line| {
        let mut v = list(&a[0]).as_ref().clone();
        let mut failure = None;
        v.sort_by(|x, y| match it.compare(x, y, line) {
            Ok(o) => o,
            Err(e) => {
                failure.get_or_insert(e);
                std::cmp::Ordering::Equal
            }
        });
        match failure {
            Some(e) => Err(e),
            None => Ok(list_of(v)),
        }
    });
    add(
        it,
        "map",
        vec![list_t.clone(), function.clone()],
        false,
        |it, a, line| {
            let mut out = Vec::with_capacity(list(&a[0]).len());
            for x in list(&a[0]).iter() {
                out.push(it.apply(a[1].clone(), vec![x.clone()], line)?);
            }
            Ok(list_of(out))
        },
    );
    add(
        it,
        "filter",
        vec![list_t.clone(), function.clone()],
        false,
        |it, a, line| {
            let mut out = Vec::new();
            for x in list(&a[0]).iter() {
                if truthy(it.apply(a[1].clone(), vec![x.clone()], line)?, "filter の関数", line)? {
                    out.push(x.clone());
                }
            }
            Ok(list_of(out))
        },
    );
    add(
        it,
        "find",
        vec![list_t.clone(), function.clone()],
        false,
        |it, a, line| {
            for x in list(&a[0]).iter() {
                if truthy(it.apply(a[1].clone(), vec![x.clone()], line)?, "find の関数", line)? {
                    return Ok(x.clone());
                }
            }
            Ok(Value::Void)
        },
    );
    add(
        it,
        "any?",
        vec![list_t.clone(), function.clone()],
        false,
        |it, a, line| {
            for x in list(&a[0]).iter() {
                if truthy(it.apply(a[1].clone(), vec![x.clone()], line)?, "any? の関数", line)? {
                    return Ok(Value::Bool(true));
                }
            }
            Ok(Value::Bool(false))
        },
    );
    add(
        it,
        "all?",
        vec![list_t.clone(), function.clone()],
        false,
        |it, a, line| {
            for x in list(&a[0]).iter() {
                if !truthy(it.apply(a[1].clone(), vec![x.clone()], line)?, "all? の関数", line)? {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        },
    );
    add(
        it,
        "reduce",
        vec![list_t.clone(), any.clone(), function.clone()],
        false,
        |it, a, line| {
            let mut acc = a[1].clone();
            for x in list(&a[0]).iter() {
                acc = it.apply(a[2].clone(), vec![acc, x.clone()], line)?;
            }
            Ok(acc)
        },
    );
    add(
        it,
        "forEach",
        vec![list_t.clone(), function.clone()],
        false,
        |it, a, line| {
            for x in list(&a[0]).iter() {
                it.apply(a[1].clone(), vec![x.clone()], line)?;
            }
            Ok(Value::Void)
        },
    );
    add(
        it,
        "range",
        vec![integer.clone(), integer.clone()],
        false,
        |_, a, line| {
            let (from, to) = (int(&a[0]), int(&a[1]));
            let n = (to - from).to_i64().unwrap_or(0);
            if n > 50_000_000 {
                return err("range が大きすぎます", line);
            }
            let mut out = Vec::new();
            let mut i = from.clone();
            while &i < to {
                out.push(Value::Int(i.clone()));
                i += 1;
            }
            Ok(list_of(out))
        },
    );
    add(it, "range", vec![integer.clone()], false, |it, a, line| {
        let f = it.prelude.lookup("range").unwrap();
        it.apply(f, vec![Value::Int(BigInt::zero()), a[0].clone()], line)
    });

    // ---- 型
    add(it, "toString", vec![type_t], false, |_, a, _| {
        Ok(Value::str(&a[0].repr()))
    });

    // ---- 副作用
    add(it, "error!", vec![string], false, |_, a, line| {
        err(s(&a[0]).to_string(), line)
    });
    add(it, "readLine!", vec![], false, |_, _, _| {
        let mut buf = String::new();
        match std::io::stdin().read_line(&mut buf) {
            Ok(0) | Err(_) => Ok(Value::Void),
            Ok(_) => Ok(Value::str(buf.trim_end_matches(['\n', '\r']))),
        }
    });
}
