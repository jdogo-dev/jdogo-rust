#![allow(deprecated)] // also exercises the 2.x names, kept until 3.1
//! Unit tests: numbers, strings in every mode, ditto and differences, errors and limits, typed text,
//! the value model and column choices that must match the Java codec byte for byte.

use jdogo::{
    decode, decode_with, encode, encode_readable, encode_readable_with, encode_typed, encode_value,
    encode_with, from_json, jdogo, read, read_with, to_json, DecodeOptions, EncodeOptions, Error,
    Map, ReadableOptions, Value,
};

fn big(s: &str) -> Value {
    Value::from_integer_digits(s).unwrap()
}

#[test]
fn numbers() {
    let cases: Vec<(Value, &str)> = vec![
        (5.0.into(), "5"),
        ((-0.0).into(), "0"),
        (0.5.into(), ".5"),
        ((-0.25).into(), "-.25"),
        (1e21.into(), "1e+21"),
        (1e-7.into(), "1e-7"),
        (1.5e300.into(), "1.5e+300"),
        (123456789012345.0.into(), "123456789012345"),
        (1e15.into(), "1000000000000000"),
        (0.000001.into(), ".000001"),
        (5e-324.into(), "5e-324"),
        (f64::NAN.into(), "null"),
        (f64::INFINITY.into(), "null"),
        (big("1180591620717411303424"), "1180591620717411303424"),
        (u64::MAX.into(), "18446744073709551615"),
        (i128::MIN.into(), "-170141183460469231731687303715884105728"),
        (0.1f32.into(), ".1"),
    ];
    for (v, want) in cases {
        assert_eq!(encode_value(&v).unwrap(), want, "{v:?}");
    }
    assert_eq!(
        encode_readable(&jdogo!([0.5, 5.0, 1e7, 1e-4, -0.0, 123.25])).unwrap(),
        "[0.5,5.0,1.0E7,1.0E-4,-0.0,123.25]"
    );
    let v = decode("[1e-400,9223372036854775808,-9223372036854775808,007,-0,1E2,-.5]").unwrap();
    let want = Value::Array(vec![
        Value::Float(0.0),
        big("9223372036854775808"),
        Value::Int(i64::MIN),
        Value::Int(7),
        Value::Int(0),
        Value::Float(100.0),
        Value::Float(-0.5),
    ]);
    assert_eq!(v, want);
    let items = v.as_array().unwrap();
    assert!(matches!(items[1], Value::BigInt(_)));
    assert!(
        matches!(items[2], Value::Int(_)),
        "integers that fit stay i64"
    );
    assert!(matches!(items[5], Value::Float(_)), "1E2 is a float");
    assert_eq!(big("-000123"), Value::Int(-123));
    assert_eq!(big("-0000"), Value::Int(0));
    assert!(Value::from_integer_digits("1.5").is_none());
    let err = decode("1e999").unwrap_err();
    assert!(err.to_string().contains("number out of range"), "{err}");
}

#[test]
fn strings_round_trip() {
    for s in [
        "",
        " x",
        "x ",
        "true",
        "~",
        "^",
        "@x",
        "007",
        "1e5",
        "a,b",
        "[x]",
        "{a:1}",
        "line\nbreak",
        "\u{8}\u{c}\u{1}",
        "é東😀",
        "a\\b",
        "\"q\"",
        "x=y",
        "$ref",
        "(x)",
        "a;b",
        "\t",
        "-",
        ".5",
    ] {
        let rows = jdogo!([{"v": s}, {"v": s}, {"v": "other"}]);
        let texts = [
            encode(&rows).unwrap(),
            encode_readable(&rows).unwrap(),
            encode_value(&rows).unwrap(),
            encode_typed(&rows).unwrap(),
        ];
        for text in texts {
            let back = read(&text).unwrap_or_else(|e| panic!("{s:?}: {text:?}: {e}"));
            assert_eq!(back, rows, "{s:?}: {text:?}");
        }
        let one = Value::from(s);
        assert_eq!(
            decode(&encode_value(&one).unwrap()).unwrap(),
            one,
            "{s:?} alone"
        );
    }
}

#[test]
fn surrogate_escapes() {
    let v = decode(r#""😀 \ud83d x \ud83d\ude00""#).unwrap();
    assert_eq!(
        v,
        Value::from("😀 \u{FFFD} x 😀"),
        "a pair joins, a lone surrogate becomes U+FFFD"
    );
    assert_eq!(from_json(r#""\udc00""#).unwrap(), Value::from("\u{FFFD}"));
}

#[test]
fn ditto_and_differences() {
    let cities = ["Berlin", "Paris", "Rome"];
    let rows: Value = (0..7)
        .map(|i| {
            let n = if i >= 5 { 7 } else { 42 };
            jdogo!({"id": 1000 + i, "city": format!("{}{}", cities[i as usize % 3], "x".repeat(i as usize)), "n": n})
        })
        .collect();
    let text = encode(&rows).unwrap();
    assert_eq!(
        text,
        "@id+,city,n\n1000,Berlin,42\n1,Parisx,^\n1,Romexx,^\n1,Berlinxxx,^\n1,Parisxxxx,^\n1,Romexxxxx,7\n1,Berlinxxxxxx,7"
    );
    assert_eq!(decode(&text).unwrap(), rows);
}

#[test]
fn time_columns() {
    let rows = jdogo!([
        {"ts": "2026-11-01T08:05:51Z"},
        {"ts": "2026-11-01T08:06:01Z"},
        {"ts": "2026-11-01T08:06:02Z"}
    ]);
    let text = encode_with(&rows, &EncodeOptions::new().time_deltas(true)).unwrap();
    assert_eq!(text, "@ts+t\n1793520351\n10\n1");
    assert_eq!(decode(&text).unwrap(), rows);
    assert!(!encode(&rows).unwrap().contains("+t"));
    let ms = jdogo!([{"t": "0001-01-01T00:00:00.000Z"}, {"t": "9999-12-31T23:59:59.999Z"}]);
    let text = encode_with(&ms, &EncodeOptions::new().time_deltas(true)).unwrap();
    assert!(text.starts_with("@t+t3\n"), "{text}");
    assert_eq!(decode(&text).unwrap(), ms);
    assert!(
        decode("@t+t\n253402300800").is_err(),
        "year 10000 is out of range"
    );
}

#[test]
fn errors() {
    let err = decode("@a,b\n1").unwrap_err();
    assert!(matches!(err, Error::Syntax { .. }));
    assert!(
        err.to_string()
            .starts_with("Invalid JDogo document at offset"),
        "{err}"
    );
    assert_eq!(err.kind_name(), "SyntaxError");

    let deep = format!("{}{}", "[".repeat(65), "]".repeat(65));
    assert!(matches!(decode(&deep), Err(Error::Limit(_))));
    assert!(decode(&format!("{}{}", "[".repeat(64), "]".repeat(64))).is_ok());
    let small = DecodeOptions::new().max_collection(2);
    assert!(matches!(
        decode_with("[1,2,3]", &small),
        Err(Error::Limit(_))
    ));
    assert!(decode_with("[1,2]", &small).is_ok());
    assert!(matches!(
        read_with("@a\n1\n2\n3", &small),
        Err(Error::Limit(_))
    ));
    assert!(decode_with("[[1]]", &DecodeOptions::new().max_depth(1)).is_err());

    let mut deep_value = Value::from("x");
    for _ in 0..65 {
        deep_value = Value::Array(vec![deep_value]);
    }
    for r in [
        encode(&deep_value),
        encode_readable(&deep_value),
        encode_value(&deep_value),
        encode_typed(&deep_value),
    ] {
        assert!(
            matches!(r, Err(Error::Limit(_))),
            "the encoders refuse what readers would refuse"
        );
    }

    match decode("[1,") {
        Err(Error::Syntax { offset, .. }) => assert_eq!(offset, 3),
        other => panic!("{other:?}"),
    }
    for bad in [
        "[1,",
        "01",
        "1 2",
        "{\"a\":}",
        "",
        "[1,]",
        "{\"a\" 1}",
        "\"\\x\"",
        "\"a",
        "tru",
        "-",
        "1.",
        "1e",
        "\"\u{1}\"",
        "{a:1}",
    ] {
        assert!(
            matches!(from_json(bad), Err(Error::Json(_))),
            "from_json({bad:?}) should fail"
        );
    }
    for bad in [
        "[1,,2]",
        "[1,2,]",
        "{a:}",
        "{a:1,}",
        "@a,b,c\n1",
        "@=a\n",
        "@=a",
        "@a@x\n1",
        "@a+\nx",
        "@a+\n9223372036854775807\n1",
        "\"\\q\"",
        "\"\\u12\"",
        "[1",
        "@a\n\"x",
        "\"a\" b",
    ] {
        assert!(decode(bad).is_err(), "decode({bad:?}) should fail");
    }
}

#[test]
fn whitespace_and_bom() {
    assert_eq!(decode("").unwrap(), Value::Null);
    assert_eq!(decode(" \t\r\n").unwrap(), Value::Null);
    assert_eq!(read("\u{FEFF}[1]").unwrap(), jdogo!([1]));
    assert_eq!(
        decode("@a,b\r\n1,2\r\n3,4\r\n").unwrap(),
        jdogo!([{"a": 1, "b": 2}, {"a": 3, "b": 4}])
    );
}

#[test]
fn equality() {
    let b63 = big("9223372036854775808");
    let cases: Vec<(Value, Value, bool)> = vec![
        (5.into(), 5.0.into(), true),
        (5.into(), 5.5.into(), false),
        (b63.clone(), 9223372036854775808.0.into(), true),
        (b63.clone(), i64::MAX.into(), false),
        (
            big("-9223372036854775809"),
            (-9223372036854775808.0).into(),
            false,
        ),
        (i64::MIN.into(), (-9223372036854775808.0).into(), true),
        (i64::MAX.into(), 9223372036854775807.0.into(), false),
        (f64::NAN.into(), f64::NAN.into(), false),
        (f64::INFINITY.into(), b63.clone(), false),
        ("1".into(), 1.into(), false),
        (Value::Null, Value::Null, true),
        (jdogo!([1, "x"]), jdogo!([1.0, "x"]), true),
        (jdogo!({"a": 1, "b": 2}), jdogo!({"b": 2, "a": 1}), false),
        (jdogo!({"a": 1}), jdogo!({"a": 1, "b": 2}), false),
        (0.0.into(), (-0.0).into(), true),
    ];
    for (a, b, want) in cases {
        assert_eq!(a == b, want, "{a:?} == {b:?}");
        assert_eq!(b == a, want, "{b:?} == {a:?}");
    }
}

#[test]
fn typed() {
    assert_eq!(
        encode_typed(&Value::Null).unwrap(),
        "!JDOGO/2 @mode TYPED\nnull"
    );
    assert_eq!(
        encode_typed(&jdogo!({"a": 1})).unwrap(),
        "!JDOGO/2 @doc\n{a:1}"
    );
    assert_eq!(read("!JDOGO/2 @mode TYPED\nnull").unwrap(), Value::Null);
    let old = "!JDOGO/2 @mode TYPED\n@fields id:int32,name:string\n1|Ana\n2|B\\|o";
    assert_eq!(
        read(old).unwrap(),
        jdogo!([{"id": 1, "name": "Ana"}, {"id": 2, "name": "B|o"}])
    );
    assert_eq!(read("!JDOGO/2 @doc\r\n[1,2]").unwrap(), jdogo!([1, 2]));
    let ts = EncodeOptions::new().time_deltas(true);
    let text = jdogo::encode_typed_with(
        &jdogo!([{"t": "2026-01-01T00:00:00Z"}, {"t": "2026-01-01T00:00:01Z"}]),
        &ts,
    )
    .unwrap();
    assert!(text.starts_with("!JDOGO/2 @doc\n@t+t\n"), "{text}");
}

#[test]
fn legacy_1x() {
    assert_eq!(
        read("@a,b\n1|x\n2|y").unwrap(),
        jdogo!([{"a": 1, "b": "x"}, {"a": 2, "b": "y"}])
    );
    assert_eq!(read("@a,b\n1|x").unwrap(), jdogo!({"a": 1, "b": "x"}));
    assert_eq!(read("@empty[]").unwrap(), jdogo!([]));
    assert_eq!(read("@nulls[2]").unwrap(), jdogo!([null, null]));
    assert!(matches!(
        read_with("@nulls[5]", &DecodeOptions::new().max_collection(3)),
        Err(Error::Limit(_))
    ));
    assert_eq!(
        read("@a\n{x=1,y=[1,2]}\n{}").unwrap(),
        jdogo!([{"a": {"x": 1, "y": [1, 2]}}, {"a": {}}])
    );
    assert!(read("@a\n|\\").is_ok());
    // A valid document is never read as 1.x, and an invalid one without a 1.x marker keeps its error.
    assert_eq!(read("@a\nx|y").unwrap(), jdogo!([{"a": "x|y"}]));
    assert!(read("@a,b\n1").is_err());
}

#[test]
fn map_and_value_model() {
    let mut o = Map::new();
    o.insert("b", 1);
    o.insert("a", 2);
    assert_eq!(o.insert("b", 3), Some(Value::Int(1)));
    o.insert("c", Value::Null);
    assert_eq!(o.keys().collect::<Vec<_>>(), ["b", "a", "c"]);
    assert!(o.contains_key("c") && o.len() == 3 && !o.is_empty());
    assert_eq!(
        to_json(&Value::Object(o.clone())),
        r#"{"b":3,"a":2,"c":null}"#
    );
    *o.get_mut("a").unwrap() = Value::from("x");
    assert_eq!(o.remove("b"), Some(Value::Int(3)));
    assert_eq!(
        Value::Object(o.clone()).to_string(),
        r#"{"a":"x","c":null}"#
    );

    // Large objects switch to a hash index and keep their order through inserts and removals.
    let mut wide = Map::new();
    for i in (0..40).rev() {
        wide.insert(format!("k{i}"), i);
    }
    assert_eq!(wide.get("k7"), Some(&Value::Int(7)));
    wide.remove("k39");
    wide.insert("k5", 50);
    assert_eq!(wide.keys().next(), Some("k38"));
    assert_eq!(wide.get("k5"), Some(&Value::Int(50)));
    assert_eq!(wide.len(), 39);
    let text = encode(&Value::Object(wide.clone())).unwrap();
    assert_eq!(decode(&text).unwrap(), Value::Object(wide.clone()));
    assert_eq!(wide.iter().count(), (&wide).into_iter().count());
    let pairs: Vec<(String, Value)> = wide.into_iter().take(1).collect();
    assert_eq!(pairs[0].0, "k38");

    let v = jdogo!({"s": "x", "n": 1, "f": 1.5, "b": true, "l": [1], "o": {}, "z": null});
    assert_eq!(v.get("s").and_then(Value::as_str), Some("x"));
    assert_eq!(v.get("n").and_then(Value::as_i64), Some(1));
    assert_eq!(v.get("f").and_then(Value::as_f64), Some(1.5));
    assert_eq!(v.get("n").and_then(Value::as_f64), Some(1.0));
    assert_eq!(
        big("18446744073709551616").as_f64(),
        Some(18446744073709551616.0)
    );
    assert_eq!(v.get("b").and_then(Value::as_bool), Some(true));
    assert_eq!(v.get("l").and_then(Value::as_array).map(Vec::len), Some(1));
    assert!(v
        .get("o")
        .and_then(Value::as_object)
        .is_some_and(Map::is_empty));
    assert!(v.get("z").is_some_and(Value::is_null));
    assert!(v.get("missing").is_none() && Value::Null.get("x").is_none());
    assert_eq!(Value::from(Some(3u8)), Value::Int(3));
    assert_eq!(Value::from(None::<i32>), Value::Null);
    assert_eq!(Value::from(vec!["a", "b"]), jdogo!(["a", "b"]));
    assert_eq!(Value::from(String::from("s")), jdogo!("s"));
    assert_eq!(Value::from(3usize), Value::Int(3));
    assert_eq!(Value::from(-3isize), Value::Int(-3));
    assert_eq!(Value::from(u128::MAX).to_json(), u128::MAX.to_string());
    assert_eq!(Value::from(f32::INFINITY).to_json(), "null");
    assert_eq!(Value::Float(f64::NAN).to_json(), "null");
    assert_eq!(
        Value::from("a\"\\\n\r\t\u{8}\u{c}\u{1f}é").to_json(),
        r#""a\"\\\n\r\t\b\f\u001fé""#
    );
    assert_eq!(jdogo::SPEC_VERSION, "2.3.2");
}

#[test]
fn json_bridge() {
    let text = r#" {"b": [1, 2.5, -0, 1e2, "x\u00e9\n", true, false, null], "a": {"": 123456789012345678901234567890}} "#;
    let v = from_json(text).unwrap();
    assert_eq!(
        v.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["b", "a"]
    );
    assert_eq!(
        v.to_json(),
        r#"{"b":[1,2.5,0,100,"xé\n",true,false,null],"a":{"":123456789012345678901234567890}}"#
    );
    assert!(from_json(&format!("{}{}", "[".repeat(1002), "]".repeat(1002))).is_err());
    assert!(from_json("1e999").is_err());
}

#[test]
fn readable_options() {
    let rows: Value = (0..4)
        .map(|i| jdogo!({"n": i, "team": (["team/alpha", "team/beta", "team/gamma", "team/delta"][i])}))
        .collect();
    let plain = encode_readable(&rows).unwrap();
    let asked = encode_readable_with(
        &rows,
        &ReadableOptions::new().question("what about team/beta?"),
    )
    .unwrap();
    assert_ne!(plain, asked, "a quoted value keeps its column verbatim");
    assert!(plain.starts_with("@n,team^team/\n"), "{plain}");
    assert!(asked.contains("team/beta"), "{asked}");
    assert_eq!(decode(&plain).unwrap(), rows);
    assert_eq!(decode(&asked).unwrap(), rows);

    let sparse: Value = (0..4)
        .map(|i| {
            let mut m = Map::new();
            m.insert("id", i);
            m.insert(format!("f{i}"), "x");
            m.insert(format!("g{i}"), i);
            m.insert(format!("h{i}"), true);
            Value::Object(m)
        })
        .collect();
    let records = encode_readable(&sparse).unwrap();
    assert!(records.starts_with("@:id\n"), "{records}");
    let dense = encode_readable_with(&sparse, &ReadableOptions::new().dense_rows(true)).unwrap();
    assert!(!dense.starts_with("@:"), "{dense}");
    assert_eq!(read(&records).unwrap(), sparse);
    assert_eq!(read(&dense).unwrap(), sparse);
}

/// Column choices that match the Java codec byte for byte (the expected strings are Java's own
/// output): a letter before a prefix digit is one UTF-16 unit (never half of 𝐀), the digit is any
/// Unicode Nd ('٣', not '²'), a no-break space is not whitespace, and a non-empty value costs at least
/// one token.
#[test]
fn column_choices_match_java() {
    let cases: [(&[&str], &str); 5] = [
        (&["𝐀1", "𝐀2", "𝐀3"], "@c\n𝐀1\n𝐀2\n𝐀3"),
        (&["ab٣", "ab٤", "ab٥"], "@c^ab\n٣\n٤\n٥"),
        (&["xé²1", "xé²2", "xé²3"], "@c\nxé²1\nxé²2\nxé²3"),
        (&["é-", "é-", "é-\u{a0}"], "@c^é-\n\"\"\n\"\"\n\u{a0}"),
        (&[" é_", " é_", " ", " "], "@c@\" é_\";\" \"\n0\n0\n1\n1"),
    ];
    for (col, want) in cases {
        let rows: Value = col.iter().map(|s| jdogo!({"c": *s})).collect();
        let got = encode(&rows).unwrap();
        assert_eq!(got, want, "{col:?}");
        assert_eq!(decode(&got).unwrap(), rows);
    }
}
