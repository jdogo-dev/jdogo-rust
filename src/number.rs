//! Number spelling: ECMAScript's Number.toString for compact output, Java's Double.toString for readable
//! output.

/// The shortest decimal digits that read back as |x|, and the exponent n with |x| = 0.d1d2... × 10^n.
/// x must be finite and not zero.
pub(crate) fn shortest_digits(x: f64) -> (String, i32) {
    let s = format!("{:e}", x.abs()); // d.ddde-X, shortest round-trip digits
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = exp.parse().unwrap_or(0);
    (mant.replacen('.', "", 1), e + 1)
}

/// Spells a finite float as ECMAScript's Number.prototype.toString does: a plain decimal when
/// 1e-7 <= |x| < 1e21, otherwise d.ddde+N / d.ddde-N (spec 2.3 rule 1.3).
pub(crate) fn es_number(x: f64) -> String {
    if x == 0.0 {
        return "0".to_string();
    }
    let (ds, n) = shortest_digits(x);
    let k = ds.len() as i32;
    let sign = if x < 0.0 { "-" } else { "" };
    if k <= n && n <= 21 {
        return format!("{sign}{ds}{}", "0".repeat((n - k) as usize));
    }
    if 0 < n && n <= 21 {
        let (a, b) = ds.split_at(n as usize);
        return format!("{sign}{a}.{b}");
    }
    if -6 < n && n <= 0 {
        return format!("{sign}0.{}{ds}", "0".repeat((-n) as usize));
    }
    let e = n - 1;
    let mut out = format!("{sign}{}", &ds[..1]);
    if k > 1 {
        out.push('.');
        out.push_str(&ds[1..]);
    }
    if e >= 0 {
        out.push_str(&format!("e+{e}"));
    } else {
        out.push_str(&format!("e-{}", -e));
    }
    out
}

/// Spells a float as Java's Double.toString does: a plain decimal with at least one fraction digit when
/// 1e-3 <= |x| < 1e7, otherwise d.dddE<exp>. The readable encoder writes floats this way.
pub(crate) fn java_double(x: f64) -> String {
    if !x.is_finite() {
        return "null".to_string();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    let (ds, n) = shortest_digits(x);
    let mut ds = ds.trim_end_matches('0').to_string();
    if ds.is_empty() {
        ds.push('0');
    }
    let sign = if x < 0.0 { "-" } else { "" };
    let a = x.abs();
    let len = ds.len() as i32;
    if (1e-3..1e7).contains(&a) {
        if n <= 0 {
            return format!("{sign}0.{}{ds}", "0".repeat((-n) as usize));
        }
        if n >= len {
            return format!("{sign}{ds}{}.0", "0".repeat((n - len) as usize));
        }
        let (p, q) = ds.split_at(n as usize);
        return format!("{sign}{p}.{q}");
    }
    let frac = if ds.len() > 1 { &ds[1..] } else { "0" };
    format!("{sign}{}.{frac}E{}", &ds[..1], n - 1)
}

/// A float with no fraction and magnitude below 10^15, which writers spell as an integer (spec 2.3
/// rule 1.1).
pub(crate) fn whole_under_1e15(x: f64) -> bool {
    x == x.trunc() && x.abs() < 1e15
}

/// Writes '0.5' as '.5' and '-0.5' as '-.5' (spec 2.1 rule 5.6).
pub(crate) fn drop_leading_zero(s: String) -> String {
    if let Some(rest) = s.strip_prefix("0.") {
        return format!(".{rest}");
    }
    if let Some(rest) = s.strip_prefix("-0.") {
        return format!("-.{rest}");
    }
    s
}

/// A float in a compact document: NaN and infinities as null (spec 2.1 rule 5.4), whole numbers below
/// 10^15 as integers with -0 as 0, anything else in ECMAScript spelling without the leading zero.
pub(crate) fn compact_float(x: f64) -> String {
    if !x.is_finite() {
        return "null".to_string();
    }
    if whole_under_1e15(x) {
        return (x as i64).to_string();
    }
    drop_leading_zero(es_number(x))
}
