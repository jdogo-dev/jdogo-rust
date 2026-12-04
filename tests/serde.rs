//! The `serde` feature: any Serialize / Deserialize type, struct fields in declaration order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Item {
    sku: String,
    qty: u32,
    price: f32,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Order {
    id: u64,
    items: Vec<Item>,
    note: Option<String>,
}

#[test]
fn structs_keep_field_order_and_float32_digits() {
    let order = Order {
        id: 7,
        items: vec![
            Item {
                sku: "A-1".into(),
                qty: 2,
                price: 0.1,
            },
            Item {
                sku: "A-2".into(),
                qty: 1,
                price: 2.5,
            },
        ],
        note: None,
    };
    let text = jdogo::to_string(&order).unwrap();
    assert_eq!(
        text,
        "@=id,items[]{sku,qty,price},note\n7,[A-1,2,.1;A-2,1,2.5],~"
    );
    let back: Order = jdogo::from_str(&text).unwrap();
    assert_eq!(back, order);
}

#[test]
fn maps_values_and_errors() {
    let mut m = BTreeMap::new();
    m.insert("b", 1u64);
    m.insert("a", u64::MAX);
    assert_eq!(
        jdogo::to_string(&m).unwrap(),
        "{a:18446744073709551615,b:1}"
    );
    let v = jdogo::to_value(&vec![Some(1.5), None]).unwrap();
    assert_eq!(v, jdogo::jdogo!([1.5, null]));
    let back: Vec<Option<f64>> = jdogo::from_value(&v).unwrap();
    assert_eq!(back, vec![Some(1.5), None]);
    let err = jdogo::from_str::<Order>("{id:1}").unwrap_err();
    assert!(matches!(err, jdogo::Error::Serde(_)), "{err}");
    assert_eq!(err.kind_name(), "SerdeError");
    let limits = jdogo::DecodeOptions::new().max_depth(1);
    assert!(jdogo::from_str_with::<Vec<Vec<u8>>>("[[1]]", &limits).is_err());
}
