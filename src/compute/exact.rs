//! Exact decimal arithmetic for compute's sums and averages, and Python-style number spelling.
//!
//! A small signed decimal (base 10^9 limbs and a scale) is enough here: compute only adds numbers and
//! divides a total by a count, so no decimal or big-integer crate is needed.

use crate::number::shortest_digits;
use crate::value::Value;

const BASE: u64 = 1_000_000_000;

/// A signed decimal `mag × 10^-scale`, the magnitude in base 10^9 limbs, least significant first.
#[derive(Clone, Debug, Default)]
pub(crate) struct Dec {
    neg: bool,
    mag: Vec<u32>,
    scale: u32,
}

fn trim(mag: &mut Vec<u32>) {
    while mag.last() == Some(&0) {
        mag.pop();
    }
}

fn mag_from_digits(digits: &str) -> Vec<u32> {
    let bytes = digits.as_bytes();
    let mut mag = Vec::with_capacity(bytes.len() / 9 + 1);
    let mut end = bytes.len();
    while end > 0 {
        let start = end.saturating_sub(9);
        let mut limb = 0u32;
        for b in &bytes[start..end] {
            limb = limb * 10 + u32::from(b - b'0');
        }
        mag.push(limb);
        end = start;
    }
    trim(&mut mag);
    mag
}

fn mag_digits(mag: &[u32]) -> String {
    match mag.split_last() {
        None => "0".to_string(),
        Some((top, rest)) => {
            let mut s = top.to_string();
            for limb in rest.iter().rev() {
                s.push_str(&format!("{limb:09}"));
            }
            s
        }
    }
}

fn mag_cmp(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    a.len()
        .cmp(&b.len())
        .then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn mag_add(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let mut carry = 0u64;
    for i in 0..a.len().max(b.len()) {
        let s = u64::from(*a.get(i).unwrap_or(&0)) + u64::from(*b.get(i).unwrap_or(&0)) + carry;
        out.push((s % BASE) as u32);
        carry = s / BASE;
    }
    if carry > 0 {
        out.push(carry as u32);
    }
    out
}

/// a - b, with a >= b.
fn mag_sub(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (i, &x) in a.iter().enumerate() {
        let mut d = i64::from(x) - i64::from(*b.get(i).unwrap_or(&0)) - borrow;
        borrow = 0;
        if d < 0 {
            d += BASE as i64;
            borrow = 1;
        }
        out.push(d as u32);
    }
    trim(&mut out);
    out
}

fn mag_mul_small(mag: &mut Vec<u32>, m: u32) {
    let mut carry = 0u64;
    for limb in mag.iter_mut() {
        let p = u64::from(*limb) * u64::from(m) + carry;
        *limb = (p % BASE) as u32;
        carry = p / BASE;
    }
    if carry > 0 {
        mag.push(carry as u32);
    }
    trim(mag);
}

fn mag_mul_pow10(mag: &mut Vec<u32>, k: u32) {
    if mag.is_empty() {
        return;
    }
    let (limbs, rest) = (k / 9, k % 9);
    if limbs > 0 {
        mag.splice(0..0, std::iter::repeat(0).take(limbs as usize));
    }
    if rest > 0 {
        mag_mul_small(mag, 10u32.pow(rest));
    }
}

impl Dec {
    /// The decimal a number is written as: 0.1 is 0.1 and 1e308 is 10^308 (not the float's binary
    /// value). `None` for anything but a finite number.
    pub(crate) fn from_value(v: &Value) -> Option<Dec> {
        match v {
            Value::Int(i) => Some(Dec {
                neg: *i < 0,
                mag: mag_from_digits(&i.unsigned_abs().to_string()),
                scale: 0,
            }),
            Value::BigInt(s) => {
                let (neg, digits) = match s.strip_prefix('-') {
                    Some(d) => (true, d),
                    None => (false, s.as_str()),
                };
                Some(Dec {
                    neg,
                    mag: mag_from_digits(digits),
                    scale: 0,
                })
            }
            Value::Float(f) if f.is_finite() => Some(Dec::from_f64(*f)),
            _ => None,
        }
    }

    /// A finite float as the shortest decimal that reads back as it.
    pub(crate) fn from_f64(f: f64) -> Dec {
        if f == 0.0 {
            return Dec::default();
        }
        let (ds, n) = shortest_digits(f);
        let exp = n - ds.len() as i32;
        let (mag, scale) = if exp >= 0 {
            let mut mag = mag_from_digits(&ds);
            mag_mul_pow10(&mut mag, exp as u32);
            (mag, 0)
        } else {
            (mag_from_digits(&ds), (-exp) as u32)
        };
        Dec {
            neg: f < 0.0,
            mag,
            scale,
        }
    }

    fn rescale(&mut self, scale: u32) {
        if scale > self.scale {
            mag_mul_pow10(&mut self.mag, scale - self.scale);
            self.scale = scale;
        }
    }

    /// self + other, exactly.
    pub(crate) fn add(&mut self, other: &Dec) {
        let mut b = other.clone();
        let scale = self.scale.max(b.scale);
        self.rescale(scale);
        b.rescale(scale);
        if self.neg == b.neg {
            self.mag = mag_add(&self.mag, &b.mag);
        } else if mag_cmp(&self.mag, &b.mag) != std::cmp::Ordering::Less {
            self.mag = mag_sub(&self.mag, &b.mag);
        } else {
            self.mag = mag_sub(&b.mag, &self.mag);
            self.neg = b.neg;
        }
        if self.mag.is_empty() {
            self.neg = false;
        }
    }

    /// Plain digits, no exponent, no trailing fraction zeros: "200", "0.3", "-12.5".
    pub(crate) fn plain(&self) -> String {
        let digits = mag_digits(&self.mag);
        let scale = self.scale as usize;
        let mut text = if scale == 0 {
            digits
        } else {
            let padded = if digits.len() <= scale {
                format!("{}{}", "0".repeat(scale + 1 - digits.len()), digits)
            } else {
                digits
            };
            let (int, frac) = padded.split_at(padded.len() - scale);
            let frac = frac.trim_end_matches('0');
            if frac.is_empty() {
                int.to_string()
            } else {
                format!("{int}.{frac}")
            }
        };
        if self.neg && text != "0" {
            text.insert(0, '-');
        }
        text
    }

    /// The nearest float (infinite when the total is beyond the float range).
    pub(crate) fn to_f64(&self) -> f64 {
        self.plain().parse().unwrap_or(f64::NAN)
    }

    /// self / n, rounded once to the nearest float.
    pub(crate) fn div_to_f64(&self, n: u64) -> f64 {
        if n == 0 {
            return f64::NAN;
        }
        let mut digits = mag_digits(&self.mag);
        let want = n.to_string().len() + 72;
        let pad = want.saturating_sub(digits.len());
        digits.push_str(&"0".repeat(pad));
        let mut q = String::with_capacity(digits.len());
        let mut rem: u128 = 0;
        for b in digits.bytes() {
            rem = rem * 10 + u128::from(b - b'0');
            let d = rem / u128::from(n);
            rem %= u128::from(n);
            if !(q.is_empty() && d == 0) {
                q.push((b'0' + d as u8) as char);
            }
        }
        if q.is_empty() {
            return 0.0;
        }
        let sign = if self.neg { "-" } else { "" };
        format!("{sign}{q}e-{}", self.scale as usize + pad)
            .parse()
            .unwrap_or(f64::NAN)
    }

    /// Whether the decimal is a whole number.
    pub(crate) fn is_whole(&self) -> bool {
        !self.plain().contains('.')
    }

    /// Whether this decimal is exactly the shortest spelling of `f`.
    pub(crate) fn equals_f64(&self, f: f64) -> bool {
        f.is_finite() && Dec::from_f64(f).plain() == self.plain()
    }
}

/// Integer digits as a [`Value::Int`] when they fit, else a [`Value::BigInt`].
pub(crate) fn int_value(digits: &str) -> Value {
    match digits.parse::<i64>() {
        Ok(i) => Value::Int(i),
        Err(_) => Value::BigInt(digits.to_string()),
    }
}

/// The exact integer a whole float holds (its binary value, as Python's `int(x)` gives it).
pub(crate) fn float_int_digits(f: f64) -> String {
    if !f.is_finite() {
        return String::new();
    }
    let f = f.trunc();
    if f == 0.0 {
        return "0".to_string();
    }
    let bits = f.abs().to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (m, e) = if exp == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), exp - 1075)
    };
    let mut mag;
    if e <= 0 {
        mag = mag_from_digits(&(m >> (-e) as u32).to_string());
    } else {
        mag = mag_from_digits(&m.to_string());
        let mut left = e;
        while left > 0 {
            let step = left.min(29);
            mag_mul_small(&mut mag, 1u32 << step);
            left -= step;
        }
    }
    let digits = mag_digits(&mag);
    if f < 0.0 {
        format!("-{digits}")
    } else {
        digits
    }
}

/// Python's `repr(float)`: shortest digits, plain when the exponent is in -4..16, else `1e+16` style.
pub(crate) fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    let (ds, n) = shortest_digits(f);
    let sign = if f < 0.0 { "-" } else { "" };
    let e = n - 1;
    let k = ds.len() as i32;
    if (-4..16).contains(&e) {
        if n <= 0 {
            format!("{sign}0.{}{ds}", "0".repeat((-n) as usize))
        } else if n >= k {
            format!("{sign}{ds}{}.0", "0".repeat((n - k) as usize))
        } else {
            let (a, b) = ds.split_at(n as usize);
            format!("{sign}{a}.{b}")
        }
    } else {
        let mant = if k > 1 {
            format!("{}.{}", &ds[..1], &ds[1..])
        } else {
            ds.clone()
        };
        let es = if e < 0 { "-" } else { "+" };
        format!("{sign}{mant}e{es}{:02}", e.abs())
    }
}

/// Python's `math.fsum`: the correctly rounded sum of the floats.
pub(crate) fn fsum(xs: impl IntoIterator<Item = f64>) -> f64 {
    let mut partials: Vec<f64> = Vec::new();
    for mut x in xs {
        let mut i = 0;
        for j in 0..partials.len() {
            let mut y = partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            let lo = y - (hi - x);
            if lo != 0.0 {
                partials[i] = lo;
                i += 1;
            }
            x = hi;
        }
        partials.truncate(i);
        partials.push(x);
    }
    let mut n = partials.len();
    if n == 0 {
        return 0.0;
    }
    n -= 1;
    let mut hi = partials[n];
    let mut lo = 0.0;
    while n > 0 {
        let x = hi;
        n -= 1;
        let y = partials[n];
        hi = x + y;
        let yr = hi - x;
        lo = y - yr;
        if lo != 0.0 {
            break;
        }
    }
    if n > 0 && ((lo < 0.0 && partials[n - 1] < 0.0) || (lo > 0.0 && partials[n - 1] > 0.0)) {
        let y = lo * 2.0;
        let x = hi + y;
        let yr = x - hi;
        if y == yr {
            hi = x;
        }
    }
    hi
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_as_written() {
        let mut d = Dec::from_f64(0.1);
        d.add(&Dec::from_f64(0.2));
        assert_eq!(d.plain(), "0.3");
        let mut d = Dec::from_f64(1e16);
        d.add(&Dec::from_f64(0.5));
        assert_eq!(d.plain(), "10000000000000000.5");
        let mut d = Dec::from_value(&Value::Int(-5)).unwrap();
        d.add(&Dec::from_f64(2.25));
        assert_eq!(d.plain(), "-2.75");
    }

    #[test]
    fn divides_once() {
        let d = Dec::from_value(&Value::Int(10)).unwrap();
        assert_eq!(d.div_to_f64(4), 2.5);
        assert_eq!(Dec::from_f64(1.0).div_to_f64(3), 1.0 / 3.0);
    }

    #[test]
    fn python_spelling() {
        assert_eq!(py_float(1e16), "1e+16");
        assert_eq!(py_float(1e-5), "1e-05");
        assert_eq!(py_float(0.0001), "0.0001");
        assert_eq!(py_float(150000.0), "150000.0");
        assert_eq!(py_float(3.25), "3.25");
        assert_eq!(float_int_digits(1e23), "99999999999999991611392");
        assert_eq!(fsum([0.1; 10]), 1.0);
    }
}
