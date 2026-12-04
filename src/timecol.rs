//! Time columns (spec 2.2, '+t' and '+t3'): canonical UTC timestamps stored as differences in seconds or
//! milliseconds. Integer calendar arithmetic (proleptic Gregorian, UTC), identical in every SDK, so a
//! timestamp always comes back as the exact same string.

use crate::value::Value;

/// '+t': YYYY-MM-DDTHH:MM:SSZ
pub(crate) const UNIT_SECONDS: u8 = 0;
/// '+t3': YYYY-MM-DDTHH:MM:SS.sssZ
pub(crate) const UNIT_MILLIS: u8 = 3;

const DAYS_IN_MONTH: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

fn time_min_seconds() -> i64 {
    days_from_civil(1, 1, 1) * 86400
}

fn time_max_seconds() -> i64 {
    days_from_civil(9999, 12, 31) * 86400 + 86399
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Reads a canonical UTC timestamp: seconds since 1970 for 'YYYY-MM-DDTHH:MM:SSZ' (unit 0) or
/// milliseconds for 'YYYY-MM-DDTHH:MM:SS.sssZ' (unit 3). None for anything else, including dates that
/// do not exist, leap seconds and the year 0000.
pub(crate) fn parse_timestamp(s: &str) -> Option<(u8, i64)> {
    let (unit, shape): (u8, &[u8]) = match s.len() {
        20 => (UNIT_SECONDS, b"dddd-dd-ddTdd:dd:ddZ"),
        24 => (UNIT_MILLIS, b"dddd-dd-ddTdd:dd:dd.dddZ"),
        _ => return None,
    };
    let b = s.as_bytes();
    for (i, &c) in shape.iter().enumerate() {
        let ok = if c == b'd' {
            b[i].is_ascii_digit()
        } else {
            b[i] == c
        };
        if !ok {
            return None;
        }
    }
    let num = |from: usize, to: usize| {
        b[from..to]
            .iter()
            .fold(0i64, |n, &c| n * 10 + i64::from(c - b'0'))
    };
    let (y, mo, d) = (num(0, 4), num(5, 7), num(8, 10));
    let (h, mi, sec) = (num(11, 13), num(14, 16), num(17, 19));
    if y < 1 || !(1..=12).contains(&mo) || h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    let mut dim = DAYS_IN_MONTH[(mo - 1) as usize];
    if mo == 2 && y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
        dim = 29;
    }
    if d < 1 || d > dim {
        return None;
    }
    let seconds = days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + sec;
    if unit == UNIT_SECONDS {
        return Some((unit, seconds));
    }
    Some((unit, seconds * 1000 + num(20, 23)))
}

/// Writes a '+t' (unit 0) or '+t3' (unit 3) value back as its canonical string; None outside the years
/// 0001 to 9999.
pub(crate) fn format_timestamp(unit: u8, value: i64) -> Option<String> {
    let (seconds, millis) = if unit == UNIT_MILLIS {
        (value.div_euclid(1000), value.rem_euclid(1000))
    } else {
        (value, 0)
    };
    if seconds < time_min_seconds() || seconds > time_max_seconds() {
        return None;
    }
    let days = seconds.div_euclid(86400);
    let rem = seconds - days * 86400;
    let (y, m, d) = civil_from_days(days);
    let base = format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    );
    if unit == UNIT_MILLIS {
        Some(format!("{base}.{millis:03}Z"))
    } else {
        Some(format!("{base}Z"))
    }
}

/// The unit when every value is a canonical timestamp of the same precision.
pub(crate) fn time_column(vals: &[&Value]) -> Option<u8> {
    let mut unit = None;
    for v in vals {
        let Value::String(s) = v else { return None };
        let (u, _) = parse_timestamp(s)?;
        if unit.is_some_and(|x| x != u) {
            return None;
        }
        unit = Some(u);
    }
    unit
}
