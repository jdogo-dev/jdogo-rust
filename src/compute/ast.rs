//! The compute grammar: a lexer, a recursive descent parser and the expression tree. Model text is
//! only ever parsed, never run.

use super::card::py_json_str;
use super::py_str;
use crate::value::Value;
use std::fmt;

/// An aggregate name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AggName {
    Count,
    CountDistinct,
    Sum,
    Avg,
    Min,
    Max,
    Median,
}

impl AggName {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            AggName::Count => "count",
            AggName::CountDistinct => "count_distinct",
            AggName::Sum => "sum",
            AggName::Avg => "avg",
            AggName::Min => "min",
            AggName::Max => "max",
            AggName::Median => "median",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Agg {
    pub name: AggName,
    pub path: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Op {
    fn parse(s: &str) -> Op {
        match s {
            "=" => Op::Eq,
            "!=" => Op::Ne,
            "<" => Op::Lt,
            "<=" => Op::Le,
            ">" => Op::Gt,
            _ => Op::Ge,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Op::Eq => "=",
            Op::Ne => "!=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
        }
    }
}

/// Group rows by a key and score each group with count / sum / avg.
#[derive(Clone, Debug)]
pub(crate) struct GroupBy {
    pub group_path: Vec<String>,
    pub agg: Agg,
    pub top: bool,
    pub limit: Option<i64>,
    pub rank_all: bool,
    pub having: Option<(Op, Value)>,
}

/// ratio(A, B) = A / B; percent(A) = 100 * A / count; percent(A, B) = 100 * A / B.
#[derive(Clone, Debug)]
pub(crate) struct Ratio {
    pub num: Box<Query>,
    pub den: Option<Box<Query>>,
    pub percent: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Head {
    Agg(Agg),
    GroupBy(GroupBy),
    Ratio(Ratio),
}

#[derive(Clone, Debug)]
pub(crate) enum Cond {
    Or(Box<Cond>, Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Not(Box<Cond>),
    Compare(Vec<String>, Op, Value),
    In(Vec<String>, Vec<Value>),
    IsNull(Vec<String>),
    IsNotNull(Vec<String>),
    IsMissing(Vec<String>),
    IsPresent(Vec<String>),
}

#[derive(Clone, Debug)]
pub(crate) struct Query {
    pub head: Head,
    pub cond: Option<Cond>,
}

impl Cond {
    /// The paths a condition reads, left to right.
    pub(crate) fn paths(&self) -> Vec<&Vec<String>> {
        let mut out = Vec::new();
        self.collect_paths(&mut out);
        out
    }

    fn collect_paths<'a>(&'a self, out: &mut Vec<&'a Vec<String>>) {
        match self {
            Cond::Or(a, b) | Cond::And(a, b) => {
                a.collect_paths(out);
                b.collect_paths(out);
            }
            Cond::Not(c) => c.collect_paths(out),
            Cond::Compare(p, _, _)
            | Cond::In(p, _)
            | Cond::IsNull(p)
            | Cond::IsNotNull(p)
            | Cond::IsMissing(p)
            | Cond::IsPresent(p) => out.push(p),
        }
    }

    pub(crate) fn paths_mut(&mut self) -> Vec<&mut Vec<String>> {
        let mut out = Vec::new();
        self.collect_paths_mut(&mut out);
        out
    }

    fn collect_paths_mut<'a>(&'a mut self, out: &mut Vec<&'a mut Vec<String>>) {
        match self {
            Cond::Or(a, b) | Cond::And(a, b) => {
                a.collect_paths_mut(out);
                b.collect_paths_mut(out);
            }
            Cond::Not(c) => c.collect_paths_mut(out),
            Cond::Compare(p, _, _)
            | Cond::In(p, _)
            | Cond::IsNull(p)
            | Cond::IsNotNull(p)
            | Cond::IsMissing(p)
            | Cond::IsPresent(p) => out.push(p),
        }
    }
}

// ------------------------------------------------------------------ display (as the Python SDK prints)

fn literal(v: &Value) -> String {
    match v {
        Value::String(s) => py_json_str(s),
        other => py_str(other),
    }
}

impl fmt::Display for Agg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.path, self.name) {
            (Some(p), AggName::CountDistinct) => write!(f, "count distinct({})", p.join(".")),
            (Some(p), n) => write!(f, "{}({})", n.as_str(), p.join(".")),
            (None, n) => f.write_str(n.as_str()),
        }
    }
}

impl fmt::Display for GroupBy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let order = if self.top { "top" } else { "bottom" };
        let lead = if self.rank_all {
            "rank ".to_string()
        } else if self.limit.unwrap_or(0) > 1 {
            format!("{order} {} ", self.limit.unwrap_or(0))
        } else if !self.top {
            "bottom ".to_string()
        } else {
            String::new()
        };
        write!(
            f,
            "{lead}group by {} with {}",
            self.group_path.join("."),
            self.agg
        )?;
        if let Some((op, v)) = &self.having {
            write!(f, " having {} {}", op.as_str(), py_str(v))?;
        }
        Ok(())
    }
}

impl fmt::Display for Head {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Head::Agg(a) => a.fmt(f),
            Head::GroupBy(g) => g.fmt(f),
            Head::Ratio(r) => {
                let name = if r.percent { "percent" } else { "ratio" };
                write!(f, "{name}({}", r.num)?;
                if let Some(d) = &r.den {
                    write!(f, ", {d}")?;
                }
                f.write_str(")")
            }
        }
    }
}

impl fmt::Display for Cond {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cond::Or(a, b) => write!(f, "({a} or {b})"),
            Cond::And(a, b) => write!(f, "({a} and {b})"),
            Cond::Not(c) => write!(f, "not {c}"),
            Cond::Compare(p, op, v) => write!(f, "{} {} {}", p.join("."), op.as_str(), literal(v)),
            Cond::In(p, vs) => {
                let items: Vec<String> = vs.iter().map(literal).collect();
                write!(f, "{} in [{}]", p.join("."), items.join(", "))
            }
            Cond::IsNull(p) => write!(f, "{} is null", p.join(".")),
            Cond::IsNotNull(p) => write!(f, "{} is not null", p.join(".")),
            Cond::IsMissing(p) => write!(f, "{} is missing", p.join(".")),
            Cond::IsPresent(p) => write!(f, "{} is present", p.join(".")),
        }
    }
}

impl fmt::Display for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cond {
            Some(c) => write!(f, "{} where {c}", self.head),
            None => self.head.fmt(f),
        }
    }
}

// ------------------------------------------------------------------ lexer

#[derive(Clone, Debug)]
struct Token {
    kind: &'static str,
    text: String,
    num: Option<Value>,
    pos: usize,
}

const KEYWORDS: &[(&str, &str)] = &[
    ("count", "COUNT"),
    ("sum", "SUM"),
    ("avg", "AVG"),
    ("min", "MIN"),
    ("max", "MAX"),
    ("where", "WHERE"),
    ("or", "OR"),
    ("and", "AND"),
    ("not", "NOT"),
    ("in", "IN"),
    ("is", "IS"),
    ("null", "NULL"),
    ("true", "TRUE"),
    ("false", "FALSE"),
    ("distinct", "DISTINCT"),
    ("group", "GROUP"),
    ("by", "BY"),
    ("with", "WITH"),
    ("top", "TOP"),
    ("bottom", "BOTTOM"),
];

fn tok(kind: &'static str, text: impl Into<String>, pos: usize) -> Token {
    Token {
        kind,
        text: text.into(),
        num: None,
        pos,
    }
}

fn number_literal(text: &str) -> Result<Value, String> {
    if text.contains('.') {
        return text
            .parse::<f64>()
            .map(Value::Float)
            .map_err(|_| format!("could not convert string to float: '{text}'"));
    }
    let (neg, digits) = match text.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, text),
    };
    let digits = digits.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if neg && digits != "0" { "-" } else { "" };
    Ok(super::exact::int_value(&format!("{sign}{digits}")))
}

fn tokenize(s: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < n {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        match c {
            '(' => tokens.push(tok("LPAREN", "(", i)),
            ')' => tokens.push(tok("RPAREN", ")", i)),
            '[' => tokens.push(tok("LBRACKET", "[", i)),
            ']' => tokens.push(tok("RBRACKET", "]", i)),
            ',' => tokens.push(tok("COMMA", ",", i)),
            '.' => tokens.push(tok("DOT", ".", i)),
            '=' => tokens.push(tok("OP", "=", i)),
            '!' => {
                if next == Some('=') {
                    tokens.push(tok("OP", "!=", i));
                    i += 1;
                } else {
                    return Err(format!("Unexpected character '!' at pos {i}"));
                }
            }
            '<' | '>' => {
                if next == Some('=') {
                    tokens.push(tok("OP", format!("{c}="), i));
                    i += 1;
                } else {
                    tokens.push(tok("OP", c.to_string(), i));
                }
            }
            '"' | '\'' => {
                let start = i;
                i += 1;
                let mut text = String::new();
                while i < n && chars[i] != c {
                    if chars[i] == '\\' && i + 1 < n {
                        i += 1;
                    }
                    text.push(chars[i]);
                    i += 1;
                }
                if i >= n {
                    return Err(format!("Unterminated string literal at pos {start}"));
                }
                tokens.push(tok("STRING", text, start));
            }
            _ if c.is_ascii_digit() || (c == '-' && next.is_some_and(|d| d.is_ascii_digit())) => {
                let start = i;
                i += 1;
                while i < n && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                let num = number_literal(&text)?;
                tokens.push(Token {
                    kind: "NUMBER",
                    text,
                    num: Some(num),
                    pos: start,
                });
                continue;
            }
            _ if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < n && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let lower = word.to_lowercase();
                match KEYWORDS.iter().find(|(k, _)| *k == lower) {
                    Some((k, kind)) => tokens.push(tok(kind, *k, start)),
                    None => tokens.push(tok("IDENT", word, start)),
                }
                continue;
            }
            _ => return Err(format!("Unexpected character '{c}' at pos {i}")),
        }
        i += 1;
    }
    tokens.push(tok("EOF", "", n));
    Ok(tokens)
}

// ------------------------------------------------------------------ parser

type PResult<T> = Result<T, String>;

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn current(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn peek(&self, offset: usize) -> &'static str {
        let i = (self.pos + offset).min(self.tokens.len() - 1);
        self.tokens[i].kind
    }

    fn is_word(&self, offset: usize, word: &str) -> bool {
        let i = (self.pos + offset).min(self.tokens.len() - 1);
        let t = &self.tokens[i];
        t.kind == "IDENT" && t.text.to_lowercase() == word
    }

    fn consume(&mut self, expected: Option<&str>) -> PResult<Token> {
        let t = self.current().clone();
        if let Some(k) = expected {
            if t.kind != k {
                return Err(format!("Expected {k} but got {} at pos {}", t.kind, t.pos));
            }
        }
        self.pos += 1;
        Ok(t)
    }

    fn expect(&mut self, kind: &str) -> PResult<Token> {
        self.consume(Some(kind))
    }

    fn consume_ident(&mut self) -> PResult<String> {
        let t = self.current().clone();
        if matches!(
            t.kind,
            "IDENT" | "GROUP" | "BY" | "TOP" | "BOTTOM" | "WITH" | "DISTINCT"
        ) {
            self.pos += 1;
            return Ok(t.text);
        }
        Err(format!(
            "Expected identifier but got {} at pos {}",
            t.kind, t.pos
        ))
    }

    fn parse_path(&mut self) -> PResult<Vec<String>> {
        let mut parts = vec![self.consume_ident()?];
        if self.peek(0) == "LBRACKET" {
            self.expect("LBRACKET")?;
            self.expect("RBRACKET")?;
        }
        while self.peek(0) == "DOT" {
            self.expect("DOT")?;
            parts.push(self.consume_ident()?);
            if self.peek(0) == "LBRACKET" {
                self.expect("LBRACKET")?;
                self.expect("RBRACKET")?;
            }
        }
        Ok(parts)
    }

    fn parse_value(&mut self) -> PResult<Value> {
        let t = self.current().clone();
        let v = match t.kind {
            "STRING" => Value::String(t.text),
            "NUMBER" => t.num.unwrap_or(Value::Null),
            "TRUE" => Value::Bool(true),
            "FALSE" => Value::Bool(false),
            _ => {
                return Err(format!(
                    "Expected value literal but got {} at pos {}",
                    t.kind, t.pos
                ))
            }
        };
        self.pos += 1;
        Ok(v)
    }

    fn parse_ratio(&mut self) -> PResult<Query> {
        let percent = self.consume(None)?.text.to_lowercase() == "percent";
        self.expect("LPAREN")?;
        let num = self.parse_simple_query()?;
        let mut den = None;
        if self.peek(0) == "COMMA" {
            self.expect("COMMA")?;
            den = Some(Box::new(self.parse_simple_query()?));
        } else if !percent {
            return Err("ratio needs two aggregates: ratio(A, B)".into());
        }
        self.expect("RPAREN")?;
        if self.peek(0) != "EOF" {
            let t = self.current();
            let name = if percent { "percent" } else { "ratio" };
            return Err(format!(
                "Unexpected token {} after {name}(...) at pos {}",
                t.kind, t.pos
            ));
        }
        Ok(Query {
            head: Head::Ratio(Ratio {
                num: Box::new(num),
                den,
                percent,
            }),
            cond: None,
        })
    }

    fn parse_simple_query(&mut self) -> PResult<Query> {
        let agg = self.parse_agg()?;
        let mut cond = None;
        if self.peek(0) == "WHERE" {
            self.expect("WHERE")?;
            cond = Some(self.parse_cond()?);
        }
        Ok(Query {
            head: Head::Agg(agg),
            cond,
        })
    }

    fn parse_having(&mut self) -> PResult<Option<(Op, Value)>> {
        if !self.is_word(0, "having") {
            return Ok(None);
        }
        self.pos += 1;
        let op = self.current().clone();
        if op.kind != "OP" {
            return Err(format!(
                "having needs a comparison such as '> 10' at pos {}",
                op.pos
            ));
        }
        self.pos += 1;
        let num = self.current().clone();
        if num.kind != "NUMBER" {
            return Err(format!(
                "having compares the group score with a number, at pos {}",
                num.pos
            ));
        }
        self.pos += 1;
        Ok(Some((Op::parse(&op.text), num.num.unwrap_or(Value::Null))))
    }

    fn group_agg(&mut self) -> PResult<Agg> {
        let sub = self.parse_agg()?;
        if !matches!(sub.name, AggName::Count | AggName::Sum | AggName::Avg) {
            return Err(format!(
                "group by only supports count, sum, avg; got {}",
                sub.name.as_str()
            ));
        }
        Ok(sub)
    }

    fn parse_query(&mut self) -> PResult<Query> {
        if (self.is_word(0, "ratio") || self.is_word(0, "percent")) && self.peek(1) == "LPAREN" {
            return self.parse_ratio();
        }
        let mut rank_all = false;
        if self.is_word(0, "rank") && self.peek(1) == "GROUP" {
            self.pos += 1;
            rank_all = true;
        }
        let mut top = true;
        let mut order = "top".to_string();
        let mut has_order = false;
        let mut limit = None;
        if matches!(self.peek(0), "TOP" | "BOTTOM") && !rank_all {
            order = self.consume(None)?.text;
            top = order == "top";
            has_order = true;
            if self.peek(0) == "NUMBER" {
                let t = self.consume(None)?;
                match t.num {
                    Some(Value::Int(n)) if n >= 1 => limit = Some(n),
                    _ => {
                        return Err(format!(
                            "{order} needs a whole number of groups, got {}",
                            t.text
                        ))
                    }
                }
            }
        }
        let mut cond = None;
        let head;
        if self.peek(0) == "GROUP" {
            self.expect("GROUP")?;
            self.expect("BY")?;
            let group_path = self.parse_path()?;
            self.expect("WITH")?;
            let agg = self.group_agg()?;
            let mut having = self.parse_having()?;
            if self.peek(0) == "WHERE" {
                self.expect("WHERE")?;
                cond = Some(self.parse_cond()?);
            }
            if having.is_none() {
                having = self.parse_having()?;
            }
            head = Head::GroupBy(GroupBy {
                group_path,
                agg,
                top,
                limit,
                rank_all,
                having,
            });
        } else {
            let agg = self.parse_agg()?;
            if self.peek(0) == "WHERE" {
                self.expect("WHERE")?;
                cond = Some(self.parse_cond()?);
            }
            if self.peek(0) == "GROUP" {
                self.expect("GROUP")?;
                self.expect("BY")?;
                let group_path = self.parse_path()?;
                let sub = if self.peek(0) == "WITH" {
                    self.expect("WITH")?;
                    self.parse_agg()?
                } else {
                    agg
                };
                if !matches!(sub.name, AggName::Count | AggName::Sum | AggName::Avg) {
                    return Err(format!(
                        "group by only supports count, sum, avg; got {}",
                        sub.name.as_str()
                    ));
                }
                let mut having = self.parse_having()?;
                if self.peek(0) == "WHERE" {
                    self.expect("WHERE")?;
                    let c2 = self.parse_cond()?;
                    cond = Some(match cond {
                        Some(c) => Cond::And(Box::new(c), Box::new(c2)),
                        None => c2,
                    });
                }
                if having.is_none() {
                    having = self.parse_having()?;
                }
                head = Head::GroupBy(GroupBy {
                    group_path,
                    agg: sub,
                    top,
                    limit,
                    rank_all,
                    having,
                });
            } else if has_order || rank_all {
                let what = if rank_all { "rank" } else { order.as_str() };
                return Err(format!("{what} only supported with group by"));
            } else {
                head = Head::Agg(agg);
            }
        }
        if self.peek(0) != "EOF" {
            let t = self.current();
            return Err(format!(
                "Unexpected token {} after query at pos {}",
                t.kind, t.pos
            ));
        }
        Ok(Query { head, cond })
    }

    fn parse_agg(&mut self) -> PResult<Agg> {
        let t = self.current().clone();
        if t.kind == "COUNT" {
            self.pos += 1;
            if self.peek(0) == "DISTINCT" {
                self.expect("DISTINCT")?;
                self.expect("LPAREN")?;
                let path = self.parse_path()?;
                self.expect("RPAREN")?;
                return Ok(Agg {
                    name: AggName::CountDistinct,
                    path: Some(path),
                });
            }
            if self.peek(0) == "LPAREN" {
                self.expect("LPAREN")?;
                if self.peek(0) == "DISTINCT" {
                    self.expect("DISTINCT")?;
                    let path = self.parse_path()?;
                    self.expect("RPAREN")?;
                    return Ok(Agg {
                        name: AggName::CountDistinct,
                        path: Some(path),
                    });
                }
                if self.peek(0) == "RPAREN" {
                    self.expect("RPAREN")?;
                    return Ok(Agg {
                        name: AggName::Count,
                        path: None,
                    });
                }
                let path = self.parse_path()?;
                self.expect("RPAREN")?;
                return Ok(Agg {
                    name: AggName::Count,
                    path: Some(path),
                });
            }
            return Ok(Agg {
                name: AggName::Count,
                path: None,
            });
        }
        if self.is_word(0, "median") && self.peek(1) == "LPAREN" {
            self.pos += 1;
            self.expect("LPAREN")?;
            let path = self.parse_path()?;
            self.expect("RPAREN")?;
            return Ok(Agg {
                name: AggName::Median,
                path: Some(path),
            });
        }
        let name = match t.kind {
            "SUM" => AggName::Sum,
            "AVG" => AggName::Avg,
            "MIN" => AggName::Min,
            "MAX" => AggName::Max,
            _ => return Err(format!("Expected aggregate function at pos {}", t.pos)),
        };
        self.pos += 1;
        self.expect("LPAREN")?;
        if self.peek(0) == "DISTINCT" {
            return Err("distinct is only supported with count".into());
        }
        let path = self.parse_path()?;
        self.expect("RPAREN")?;
        Ok(Agg {
            name,
            path: Some(path),
        })
    }

    fn parse_cond(&mut self) -> PResult<Cond> {
        let mut left = self.parse_term()?;
        while self.peek(0) == "OR" {
            self.expect("OR")?;
            let right = self.parse_term()?;
            left = Cond::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> PResult<Cond> {
        let mut left = self.parse_factor()?;
        while self.peek(0) == "AND" {
            self.expect("AND")?;
            let right = self.parse_factor()?;
            left = Cond::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn nest(&mut self) -> PResult<()> {
        self.depth += 1;
        if self.depth > 32 {
            return Err("Expression nested too deeply".into());
        }
        Ok(())
    }

    fn parse_factor(&mut self) -> PResult<Cond> {
        if self.peek(0) == "NOT" {
            self.expect("NOT")?;
            self.nest()?;
            let inner = self.parse_factor()?;
            self.depth -= 1;
            return Ok(Cond::Not(Box::new(inner)));
        }
        if self.peek(0) == "LPAREN" {
            self.expect("LPAREN")?;
            self.nest()?;
            let inner = self.parse_cond()?;
            self.expect("RPAREN")?;
            self.depth -= 1;
            return Ok(inner);
        }
        self.parse_compare()
    }

    fn parse_compare(&mut self) -> PResult<Cond> {
        let path = self.parse_path()?;
        let t = self.current().clone();
        match t.kind {
            "IS" => {
                self.pos += 1;
                if self.is_word(0, "missing") {
                    self.pos += 1;
                    return Ok(Cond::IsMissing(path));
                }
                if self.is_word(0, "present") {
                    self.pos += 1;
                    return Ok(Cond::IsPresent(path));
                }
                if self.peek(0) == "NOT" {
                    self.expect("NOT")?;
                    self.expect("NULL")?;
                    return Ok(Cond::IsNotNull(path));
                }
                self.expect("NULL")?;
                Ok(Cond::IsNull(path))
            }
            "IN" => {
                self.pos += 1;
                self.expect("LBRACKET")?;
                let mut values = vec![self.parse_value()?];
                while self.peek(0) == "COMMA" {
                    self.expect("COMMA")?;
                    values.push(self.parse_value()?);
                }
                self.expect("RBRACKET")?;
                Ok(Cond::In(path, values))
            }
            "OP" => {
                self.pos += 1;
                let v = self.parse_value()?;
                Ok(Cond::Compare(path, Op::parse(&t.text), v))
            }
            _ => Err(format!("Expected comparison operator at pos {}", t.pos)),
        }
    }
}

/// The longest expression compute accepts, in characters.
pub(crate) const MAX_EXPRESSION: usize = 2000;

/// Parses a compute expression. The error is the grammar message, without a "Parse error" prefix.
pub(crate) fn parse_expression(expr: &str) -> Result<Query, String> {
    if expr.chars().count() > MAX_EXPRESSION {
        return Err("Expression too long".into());
    }
    let tokens = tokenize(expr)?;
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    p.parse_query()
}
