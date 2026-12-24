//! The full-data compute prompt: the data itself as readable JDogo, with the instruction that explains
//! it, instead of the schema card. The layout and instruction follow Python's `jdogo/_legible.py`
//! (`layout_counted`, `instruction_for`) and TypeScript's and Java's `JDogoAI.instructionFor`.

use super::{question_for_compute, COMPUTE_INSTRUCTION};
use crate::value::Value;
use crate::Error;

const NUMBER_ROWS_FROM: usize = 20;
const ROW_NUMBER_NOTE: &str = "Rows are numbered 1., 2., ... to help counting; the numbers are not part of the data, and answers should not quote rows.";
const CONCISE: &str = "JDogo: '@' header (^P prefix, $S suffix), rows newline-separated, '~' null.";
const DICT: &str =
    "JDogo: '@' header (dictionary '@v1;v2' indexed 0,1..), rows newline-separated, '~' null.";
const CONST_NOTE: &str =
    "'col=V' means every row has value V; that column is not repeated in the rows.";

/// The full-data compute prompt: [`COMPUTE_INSTRUCTION`], the data as readable JDogo with the
/// instruction that explains it (the AUTO data block of the other SDKs' query prompt: the row count
/// and, from 20 rows, numbered rows), then the question. The text is byte for byte the same as
/// `format_compute_prompt(question, data, view="full")` in Python and
/// `formatComputePrompt(question, data, "full")` in TypeScript and Java. It costs more input tokens
/// than [`format_compute_prompt`](super::format_compute_prompt); use it when the model should see the
/// values. The error is [`encode_readable`](crate::encode_readable)'s.
///
/// ```
/// use jdogo::{compute, jdogo};
///
/// let rows = jdogo!([{"id": 1, "status": "SHIPPED"}, {"id": 2, "status": "PENDING"}]);
/// let prompt = compute::format_full_compute_prompt("How many shipped?", &rows).unwrap();
/// assert!(prompt.contains("Data (2 rows):\n@id,status\n1,SHIPPED\n2,PENDING\n\nQuestion: How many shipped?"));
/// ```
pub fn format_full_compute_prompt(question: &str, data: &Value) -> Result<String, Error> {
    let body = crate::encode_readable(data)?;
    let laid = layout_counted(&instruction_for(&body), &body, "");
    let block = laid.split("\n\nQuestion:").next().unwrap_or("");
    Ok(format!(
        "{COMPUTE_INSTRUCTION}\n\n{}\n\nQuestion: {}",
        block.trim(),
        question_for_compute(question)
    ))
}

/// Data rows of a JDogo table payload (lines after the '@' header), or `None` when it is not a row table.
fn table_rows(data: &str) -> Option<usize> {
    if data.len() < 2 || !data.starts_with('@') || data.starts_with("@=") {
        return None;
    }
    let nl = data.find('\n')?;
    Some(count_lines(&data[nl + 1..]))
}

fn count_lines(s: &str) -> usize {
    s.split('\n').filter(|l| !l.is_empty()).count()
}

fn rows_word(n: usize) -> &'static str {
    if n == 1 {
        " row"
    } else {
        " rows"
    }
}

/// The AUTO layout: a row table's data label carries the row count, and a table of
/// [`NUMBER_ROWS_FROM`] rows or more has numbered rows.
fn layout_counted(instruction: &str, data: &str, question: &str) -> String {
    let mut head = if instruction.is_empty() {
        String::new()
    } else {
        format!("{instruction}\n\n")
    };
    let Some(rows) = table_rows(data) else {
        return format!("{head}Data:\n{data}\n\nQuestion: {question}");
    };
    let mut data = data.to_string();
    if rows >= NUMBER_ROWS_FROM {
        let mut lines = data.split('\n');
        let mut numbered = lines.next().unwrap_or("").to_string();
        for (i, line) in lines.enumerate() {
            numbered.push_str(&format!("\n{}. {line}", i + 1));
        }
        data = numbered;
        head = if instruction.is_empty() {
            format!("{ROW_NUMBER_NOTE}\n\n")
        } else {
            format!("{instruction} {ROW_NUMBER_NOTE}\n\n")
        };
    }
    format!(
        "{head}Data ({rows}{}):\n{data}\n\nQuestion: {question}",
        rows_word(rows)
    )
}

fn count_text(rows: usize) -> String {
    if rows < 2 {
        format!("{rows}{}", rows_word(rows))
    } else {
        format!("all {rows} rows (the complete result; nothing was left out)")
    }
}

/// The plain-language instruction naming only the header features the payload uses.
fn instruction_for(payload: &str) -> String {
    if !payload.starts_with('@') {
        return CONCISE.to_string();
    }
    if let Some(rest) = payload.strip_prefix("@:") {
        let cols = rest.split('\n').next().unwrap_or("");
        let rows = payload.matches('\n').count();
        let lead = if cols.is_empty() {
            "Each row lists".to_string()
        } else {
            format!(
                "Each row starts with {} (comma-separated), then lists",
                cols.replace(',', ", ")
            )
        };
        let mut out = format!(
            "Data has {}, one per line after the '@:' header line. {lead} only the other fields it has, as name=value separated by spaces; a field not listed is missing from that row.",
            count_text(rows)
        );
        if payload.contains("=~") || payload.contains(",~") {
            out.push_str(" '~' is null.");
        }
        return out;
    }
    let (mut header, body) = match payload.find('\n') {
        Some(nl) => (&payload[1..nl], &payload[nl + 1..]),
        None => (&payload[1..], ""),
    };
    if header.contains(';') {
        return DICT.to_string();
    }
    if header.contains('+') {
        return CONCISE.to_string();
    }
    let keyed = header.starts_with("{}");
    if keyed {
        header = &header[2..];
    }
    let Some(specs) = parse_header(header) else {
        return CONCISE.to_string();
    };
    let nulls = body.starts_with("~,")
        || body.contains(",~,")
        || body.contains(",~\n")
        || body.contains("\n~,")
        || body.ends_with(",~");
    let rows = count_lines(body);
    let empty = body
        .split('\n')
        .any(|l| l.starts_with(',') || l.ends_with(',') || l.contains(",,"));
    let mut cells = Vec::new();
    let mut notes = Vec::new();
    let nested = describe(&specs, &mut cells, &mut notes, "", "");
    let mut out = if nested {
        format!(
            "Data is a table of {}, one per line after the '@' header line. Each row's cells, in order: {}{}.",
            count_text(rows),
            if keyed { "key, " } else { "" },
            cells.join(", ")
        )
    } else {
        let mut o = format!(
            "Data is a CSV table of {}: the first line (after '@') names the columns, then one row per line.",
            count_text(rows)
        );
        if keyed {
            o.push_str(" '@{}': each row starts with its key name.");
        }
        o
    };
    for n in &notes {
        out.push(' ');
        out.push_str(n);
    }
    if nulls {
        out.push_str(" '~' is null.");
    }
    if empty {
        out.push_str(" An empty cell means the row does not have that field.");
    }
    out
}

#[derive(Default)]
struct Spec {
    raw: String,
    name: String,
    prefix: Option<String>,
    suffix: Option<String>,
    constant: bool,
    kind: u8, // 0 plain, 1 object, 2 list
    wrapped: bool,
    sub: Vec<Spec>,
}

/// Names a row's cells in order (flattened objects by their path) and notes each list, wrapped object,
/// constant and affix column, a list or wrapped object before the lists inside it.
fn describe(
    specs: &[Spec],
    cells: &mut Vec<String>,
    notes: &mut Vec<String>,
    rel: &str,
    abs: &str,
) -> bool {
    let mut nested = false;
    for s in specs {
        if s.constant {
            if !notes.iter().any(|n| n == CONST_NOTE) {
                notes.push(CONST_NOTE.to_string());
            }
            continue;
        }
        if s.kind == 1 && !s.wrapped {
            nested = true;
            describe(
                &s.sub,
                cells,
                notes,
                &format!("{rel}{}.", s.name),
                &format!("{abs}{}.", s.name),
            );
            continue;
        }
        let path = format!("{abs}{}", s.name);
        let name = format!("{rel}{}", s.name);
        cells.push(if name.contains(',') {
            format!("\"{name}\"")
        } else {
            name
        });
        if s.kind == 1 || s.kind == 2 {
            nested = true;
            let mut sub = Vec::new();
            let mut inner = Vec::new();
            describe(&s.sub, &mut sub, &mut inner, "", &format!("{path}."));
            if s.kind == 1 {
                notes.push(format!(
                    "{path} is written as ({}), left empty when missing.",
                    sub.join(",")
                ));
            } else {
                let entry = if s.wrapped {
                    format!("({}) or ~", sub.join(","))
                } else {
                    sub.join(",")
                };
                notes.push(format!(
                    "{path} is a list in [ ] with one entry per ';'; each entry is {entry}."
                ));
            }
            for n in inner {
                if n != CONST_NOTE || !notes.contains(&n) {
                    notes.push(n);
                }
            }
        } else if s.prefix.is_some() || s.suffix.is_some() {
            let what = match (&s.prefix, &s.suffix) {
                (Some(p), Some(x)) => format!("starts with '{p}' and ends with '{x}'"),
                (Some(p), None) => format!("starts with '{p}'"),
                (None, Some(x)) => format!("ends with '{x}'"),
                (None, None) => unreachable!(),
            };
            notes.push(format!(
                "In column {path} (header '{}'), every value {what}; the rows leave that part out.",
                s.raw
            ));
        }
    }
    nested
}

fn scan_header_value(h: &[u8], mut p: usize, stops: &[u8]) -> usize {
    let mut depth = 0usize;
    while p < h.len() {
        let c = h[p];
        if c == b'"' {
            p += 1;
            while p < h.len() && h[p] != b'"' {
                if h[p] == b'\\' {
                    p += 1;
                }
                p += 1;
            }
            p += 1;
            continue;
        }
        match c {
            b'[' | b'{' | b'(' => {
                if depth == 0 && stops.contains(&c) {
                    return p;
                }
                depth += 1;
            }
            b']' | b'}' | b')' => {
                if depth == 0 {
                    return p;
                }
                depth -= 1;
            }
            _ if depth == 0 && stops.contains(&c) => return p,
            _ => {}
        }
        p += 1;
    }
    p
}

/// `h[a..b]` with Python's clamping, for a scan that ends past the text (an unclosed quote).
fn clamp(h: &str, a: usize, b: usize) -> &str {
    let b = b.min(h.len());
    // Positions are on ASCII delimiters or the end, so they are character boundaries.
    h.get(a.min(b)..b).unwrap_or("")
}

fn unquote_header(s: &str) -> String {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        s.to_string()
    }
}

fn parse_header(h: &str) -> Option<Vec<Spec>> {
    let mut p = 0;
    let out = parse_specs(h, &mut p, false)?;
    (p == h.len()).then_some(out)
}

fn parse_specs(h: &str, p: &mut usize, inner: bool) -> Option<Vec<Spec>> {
    let b = h.as_bytes();
    let mut out = Vec::new();
    while *p < b.len() {
        let mut s = Spec::default();
        let start = *p;
        let e = scan_header_value(b, *p, b"{[?^$=,");
        s.name = unquote_header(clamp(h, *p, e));
        *p = e;
        if *p < b.len() && (b[*p] == b'{' || b[*p..].starts_with(b"?{")) {
            s.kind = 1;
            s.wrapped = b[*p] == b'?';
            *p += if s.wrapped { 2 } else { 1 };
            s.sub = parse_specs(h, p, true)?;
        } else if *p < b.len() && b[*p..].starts_with(b"[]") {
            s.kind = 2;
            *p += 2;
            if *p < b.len() && b[*p] == b'?' {
                s.wrapped = true;
                *p += 1;
            }
            if *p >= b.len() || b[*p] != b'{' {
                return None;
            }
            *p += 1;
            s.sub = parse_specs(h, p, true)?;
        } else {
            if *p < b.len() && b[*p] == b'=' {
                *p = scan_header_value(b, *p + 1, b",");
                s.constant = true;
            }
            if *p < b.len() && b[*p] == b'^' {
                let e = scan_header_value(b, *p + 1, b"$,");
                s.prefix = Some(unquote_header(clamp(h, *p + 1, e)));
                *p = e;
            }
            if *p < b.len() && b[*p] == b'$' {
                let e = scan_header_value(b, *p + 1, b",");
                s.suffix = Some(unquote_header(clamp(h, *p + 1, e)));
                *p = e;
            }
        }
        s.raw = clamp(h, start, *p).to_string();
        out.push(s);
        if *p >= b.len() {
            break;
        }
        match b[*p] {
            b',' => *p += 1,
            b'}' if inner => {
                *p += 1;
                return Some(out);
            }
            _ => return None,
        }
    }
    if inner {
        None
    } else {
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_headers_get_the_concise_instruction() {
        for payload in [
            "@a[b\n1", "@a?b\n1", "@a{b\n1", "@a}\n1", "@\"a\n1", "@a+b\n1",
        ] {
            assert_eq!(instruction_for(payload), CONCISE, "{payload:?}");
        }
        assert_eq!(instruction_for("@a;b\n1"), DICT);
    }
}
