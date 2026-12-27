use super::*;

fn raw(hex: &str) -> Binary {
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    Binary {
        subtype: BinarySubtype::Column,
        bytes,
    }
}

fn check(binary: Binary, values: &[Option<Bson>]) {
    let mut col = Column::new(binary).unwrap();
    for (i, expected) in values.iter().enumerate() {
        assert!(!col.finished());
        let value = col
            .read()
            .unwrap_or_else(|e| panic!("column row {i}, expected {expected:?}: {e:?}"));
        assert_eq!(&value, expected);
    }
    assert!(col.finished());
}

#[test]
fn zero_delta_run_can_follow_a_literal_but_missing_values_need_a_seed() {
    let one = Bson::Int32(1);
    let constant = encode(&[Some(&one); 121]).unwrap();
    assert_eq!(constant, raw("100001000000800f0000000000000000"));
    check(constant, &vec![Some(one.clone()); 121]);
    let mut sparse = [None; 121];
    sparse[120] = Some(&one);
    let column = encode(&sparse).unwrap();
    assert_eq!(
        column,
        raw("81f1fffffffffffffff1ffffffffffffff10000100000000")
    );
    check(column, &sparse.map(|v| v.cloned()));
}

fn round_trip(input: &[Option<Bson>]) {
    let borrowed: Vec<_> = input.iter().map(Option::as_ref).collect();
    check(encode(&borrowed).unwrap(), input);
}

#[test]
fn mongodb_8_scalar_columns() {
    // Four-row buckets read directly from MongoDB 8.0.38. The reference
    // bytes test the decoder independently of the local packing choices.
    fn sequence(hex: &str, value: impl Fn(i32) -> Bson) {
        let values: Vec<_> = (0..4).map(|i| Some(value(i))).collect();
        check(raw(hex), &values);
        round_trip(&values);
    }
    sequence("05000300000000414100800c0020000002002000", |i| {
        Bson::Binary(Binary {
            subtype: BinarySubtype::Generic,
            bytes: vec![65, 65, i as u8],
        })
    });
    sequence(
        "130001000000000000000000000000004030802c0000020020000000",
        |i| Bson::Decimal128((1 + i).to_string().parse().unwrap()),
    );
    sequence("0100000000000000f43fb04c0600640040060000", |i| {
        Bson::Double(1.25 + 0.5 * f64::from(i))
    });
    sequence("080000802c0000010020000000", |i| Bson::Boolean(i % 2 == 1));
    sequence("100000000000802c0000020020000000", Bson::Int32);
    sequence("0100000000000000f03f902c0000020020000000", |i| {
        Bson::Double(f64::from(i + 1))
    });
    sequence("0a00800c0000000000000000", |_| Bson::Null);
    sequence("0700650301014f475747ff000000802c0000000000000000", |i| {
        Bson::ObjectId(
            bson::oid::ObjectId::parse_str(format!("650301014f475747ff00000{i}")).unwrap(),
        )
    });
    sequence("02000400000061623000802c0000020020000000", |i| {
        Bson::String(format!("ab{i}"))
    });
    sequence("02000300000061610080dc1f0c000000000000", |i| {
        Bson::String(if i == 0 { "aa" } else { "b" }.into())
    });
    sequence("0900676cf00695010000800c7d00000000000000", |i| {
        Bson::DateTime(bson::DateTime::from_millis(
            1_739_578_174_567 + i64::from(i) * 1000,
        ))
    });
    sequence("1100030000002c01000080582800000000000000", |i| {
        Bson::Timestamp(bson::Timestamp {
            time: 300 + i as u32,
            increment: 3,
        })
    });
    sequence("01000000000000000000d08c0c00c800800c0000", |i| {
        Bson::Double(f64::from(i) * 1e-6)
    });
    sequence("01000000000000000000c04c0100140040010000", |i| {
        Bson::Double(f64::from(i) * 0.001)
    });
    let sparse = [None, None, Some(Bson::Int32(2)), None];
    check(
        raw("80fdffffffffffffff10000200000080feffffffffffffff00"),
        &sparse,
    );
    round_trip(&sparse);
    check(
        raw("100003000000810f000000000000000c0000000000000000"),
        &vec![Some(Bson::Int32(3)); 124],
    );
}

#[test]
fn sparse_and_long_columns() {
    for count in [
        1, 2, 7, 8, 14, 16, 59, 60, 61, 119, 120, 240, 241, 784, 1000,
    ] {
        for gap in [1, 3, 10, 61, 240, 1000] {
            let values: Vec<_> = (0..count)
                .map(|i| (i % gap == 0).then_some(Bson::Int32(i as i32)))
                .collect();
            round_trip(&values);
        }
        round_trip(&vec![Some(Bson::Int64(-7)); count]);
        round_trip(&vec![None; count]);
    }
    round_trip(&[
        Some(Bson::Int64(i64::MAX)),
        Some(Bson::Int64(i64::MIN)),
        Some(Bson::Int64(0)),
        None,
        Some(Bson::Document(bson::doc! {"nested":1})),
        Some(Bson::Array(vec![Bson::Null])),
        Some(Bson::Null),
    ]);
}

#[test]
fn incomplete_and_invalid_columns_return_errors() {
    for hex in [
        "",
        "0800",
        "10000100",
        "8000",
        "80",
        "00ff00",
        "809e00",
        "80000000000000000000",
        "80a70000000000000000",
        "10800100000000",
    ] {
        assert!(
            Column::new(raw(hex)).and_then(|mut c| c.read()).is_err(),
            "{hex}"
        );
    }
}

#[test]
fn mongodb_8_interleaved_columns() {
    use bson::{bson, doc};
    check(raw("f2260000001030000000000002310004000000616263000332000c000000106900000000000000800c00000200200000800c00000000000000800c000002002000000000"),&(0..3).map(|i| Some(bson!([i,"abc",{"i":i}]))).collect::<Vec<_>>());
    check(
        raw("f11400000010760000000000046300050000000000800c000002002000000000"),
        &(0..3)
            .map(|i| Some(bson!({"v":i,"c":[]})))
            .collect::<Vec<_>>(),
    );
    check(raw("f11a00000010610001000000107800010000001079000300000000800b00f8ff0b000400800b00f8ffffffffff80fbffffff030004000000"),&[Some(bson!({"a":1,"x":1})),None,Some(bson!({"a":2,"y":3})),Some(bson!({"a":3,"y":4}))]);
    check(raw("f21a00000010300001000000103100020000001032000200000000800b00000018000400800b00f8ff0b00feff80fbffffff0300feff0000"),&[Some(bson!([1,2])),Some(bson!([1])),Some(bson!([4,3,2])),Some(bson!([5]))]);
    check(raw("f10f000000107800000000000a7900008182aaaaaaaaaaaaaa260882200882200881020000000000000006000000000000000000"),&(0..40).map(|i| Some(Bson::Document(doc! {"x":i,"y":null}))).collect::<Vec<_>>());
}
