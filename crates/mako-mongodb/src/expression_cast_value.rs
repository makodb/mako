//! Conversion dispatch keeps validation failures separate from convertible values.
use super::super::inspection::type_name;
use super::{error, failure, Result, Value};
use crate::command::{bson_type_name, element_name};
use base64::{
    alphabet,
    engine::{general_purpose, DecodePaddingMode},
    Engine,
};
use bson::{spec::BinarySubtype, Binary, Bson, DateTime};
use std::borrow::Cow;

#[path = "expression_cast_date.rs"]
mod calendar;
#[path = "expression_cast_diagnostic.rs"]
mod diagnostic;
#[path = "expression_cast_number.rs"]
mod number;

pub(super) struct Target {
    kind: i32,
    subtype: Value,
}

pub(super) fn target(value: &Value) -> Result<Option<Target>> {
    if value.is_nullish() {
        return Ok(None);
    }
    let (kind, subtype) = if value.fields().is_some() {
        (
            value.get("type").cloned().unwrap_or_else(Value::missing),
            value
                .get("subtype")
                .cloned()
                .unwrap_or_else(|| Value::int32(0)),
        )
    } else {
        (value.clone(), Value::int32(0))
    };
    let kind = match kind.scalar() {
        Some(value) if value.as_string_bytes().is_some() => {
            match value.as_string_bytes().unwrap() {
                b"missing" => 0,
                b"double" => 1,
                b"string" => 2,
                b"object" => 3,
                b"array" => 4,
                b"binData" => 5,
                b"undefined" => 6,
                b"objectId" => 7,
                b"bool" => 8,
                b"date" => 9,
                b"null" => 10,
                b"regex" => 11,
                b"dbPointer" => 12,
                b"javascript" => 13,
                b"symbol" => 14,
                b"javascriptWithScope" => 15,
                b"int" => 16,
                b"timestamp" => 17,
                b"long" => 18,
                b"decimal" => 19,
                b"minKey" => -1,
                b"maxKey" => 127,
                name => {
                    return Err(crate::error::Error::from_bytes(
                        2,
                        "BadValue",
                        [b"Unknown type name: ".as_slice(), name].concat(),
                    ))
                }
            }
        }
        Some(value) if crate::compare::rank(value) == 10 => crate::key::numeric_integer(value)?
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| failure(9, "In $convert, numeric 'to' argument is not an integer"))?,
        _ => {
            return Err(failure(
                9,
                format!(
                    "$convert's 'to' argument must be a string or number, but is {}",
                    type_name(Some(&kind))
                ),
            ))
        }
    };
    if !matches!(kind, -1..=19 | 127) {
        return Err(failure(
            9,
            format!(
                "In $convert, numeric value for 'to' does not correspond to a BSON type: {kind}"
            ),
        ));
    }
    Ok(Some(Target { kind, subtype }))
}

#[derive(Clone, Copy)]
pub(super) enum Format {
    Auto,
    Base64,
    Base64Url,
    Hex,
    Utf8,
    Uuid,
}

pub(super) fn format(value: &Value) -> Result<Option<Format>> {
    if value.is_nullish() {
        return Ok(None);
    }
    let Some(value) = value.scalar().and_then(Bson::as_string_bytes) else {
        let mut problem = failure(
            4341114,
            format!(
                "$convert requires that 'format' be a string, found: {} with value ",
                type_name(Some(value))
            ),
        );
        crate::bson_diagnostic::shared(&mut problem.message, value, false)?;
        return Err(problem);
    };
    Ok(Some(match value {
        b"auto" => Format::Auto,
        b"base64" => Format::Base64,
        b"base64url" => Format::Base64Url,
        b"hex" => Format::Hex,
        b"utf8" => Format::Utf8,
        b"uuid" => Format::Uuid,
        _ => {
            return Err(crate::error::Error::from_bytes(
                4341125,
                "Location4341125",
                [
                    b"Invalid 'format' argument for $convert: ".as_slice(),
                    value,
                ]
                .concat(),
            ))
        }
    }))
}

fn unsupported(from: &str, to: &str) -> crate::error::Error {
    crate::error::Error::new(
        241,
        "ConversionFailure",
        format!("Unsupported conversion from {from} to {to} in $convert with no onError value"),
    )
}

pub(super) fn convert(input: &Value, target: Target, format: Option<Format>) -> Result<Value> {
    if target.kind == 8 {
        return Value::from_bson(Bson::Boolean(super::super::control::truthy(Some(input))?));
    }
    let unsupported_pair = || {
        // Targets have already been validated. The BSON minKey code -1
        // is the byte 0xff and missing (0) has no element type.
        let to = bson::spec::ElementType::from(target.kind as u8).map_or("missing", element_name);
        unsupported(type_name(Some(input)), to)
    };
    let value = input.scalar().ok_or_else(unsupported_pair)?;
    if target.kind == 5 {
        let mut output = binary(value, &target.subtype, format)?;
        // Decoding a binary value preserves its source tag. Apply the
        // requested BSON type to the wire bytes, including the embedded
        // length of a deprecated byte array, after validating the target.
        if let (Bson::Binary(_), Bson::Binary(data)) = (value, &mut output) {
            if data.subtype == BinarySubtype::BinaryOld {
                data.bytes = binary_bytes(data).into_owned();
            }
            data.subtype = BinarySubtype::from(binary_subtype(&target.subtype)? as u8);
        }
        return Value::from_bson(output);
    }
    let output = match target.kind {
        1 => Bson::Double(double(value)?),
        2 => return string(value, format),
        7 => match value {
            Bson::ObjectId(_) => value.clone(),
            value if value.as_string_bytes().is_some() => {
                let text = text(value)?;
                Bson::ObjectId(
                    bson::oid::ObjectId::parse_str(text)
                        .map_err(|_| diagnostic::object_id(text))?,
                )
            }
            _ => return Err(unsupported_pair()),
        },
        9 => Bson::DateTime(date(value)?),
        16 => {
            // $convert checks a double before truncating it. Decimal128
            // and the general integer coercion use the truncated value.
            if let Bson::Double(n) = value {
                if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(n) {
                    return Err(diagnostic::integer(value));
                }
            }
            Bson::Int32(integer(value, true)? as i32)
        }
        18 => Bson::Int64(integer(value, false)?),
        19 => match value {
            Bson::Decimal128(_) => value.clone(),
            Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) => {
                Bson::Decimal128(crate::arithmetic::cast_decimal(value))
            }
            Bson::Boolean(value) => Bson::Decimal128(crate::arithmetic::cast_decimal(
                &Bson::Int32(i32::from(*value)),
            )),
            Bson::DateTime(value) => Bson::Decimal128(crate::arithmetic::cast_decimal(
                &Bson::Int64(value.timestamp_millis()),
            )),
            value if value.as_string_bytes().is_some() => {
                Bson::Decimal128(number::decimal(text(value)?)?)
            }
            _ => return Err(unsupported_pair()),
        },
        _ => return Err(unsupported_pair()),
    };
    Value::from_bson(output)
}

fn text(value: &Bson) -> Result<&str> {
    std::str::from_utf8(value.as_string_bytes().ok_or_else(|| error(241))?).map_err(|_| error(241))
}

fn integer(value: &Bson, narrow: bool) -> Result<i64> {
    let number = match value {
        Bson::Boolean(value) => i64::from(*value),
        Bson::DateTime(value) if !narrow => value.timestamp_millis(),
        value if value.as_string_bytes().is_some() => {
            let text = text(value)?;
            let parsed = if narrow {
                text.parse::<i32>().map(i64::from)
            } else {
                text.parse::<i64>()
            };
            parsed.map_err(|e| diagnostic::integer_text(text, e.kind()))?
        }
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            crate::key::numeric_truncated_integer(value)?
                .ok_or_else(|| diagnostic::integer(value))?
        }
        _ => {
            return Err(unsupported(
                bson_type_name(value),
                if narrow { "int" } else { "long" },
            ))
        }
    };
    if narrow && i32::try_from(number).is_err() {
        return Err(diagnostic::overflow(value));
    }
    Ok(number)
}

fn double(value: &Bson) -> Result<f64> {
    match value {
        Bson::Boolean(value) => Ok(f64::from(u8::from(*value))),
        Bson::DateTime(value) => Ok(value.timestamp_millis() as f64),
        Bson::Decimal128(decimal) => {
            let bits = u128::from_le_bytes(decimal.bytes());
            if bits >> 122 & 31 == 31 && bits >> 121 & 1 != 0 {
                return Err(error(241));
            }
            let result = crate::arithmetic::as_double(value).unwrap();
            if bits >> 123 & 15 != 15 {
                let zero = crate::key::compare_numbers(value, &Bson::Int32(0))?
                    == std::cmp::Ordering::Equal;
                if result.is_infinite() || result.is_subnormal() || (result == 0.0 && !zero) {
                    return Err(diagnostic::overflow(value));
                }
            }
            Ok(result)
        }
        value if value.as_string_bytes().is_some() => number::double(text(value)?),
        value => crate::arithmetic::as_double(value)
            .ok_or_else(|| unsupported(bson_type_name(value), "double")),
    }
}

fn string(value: &Bson, format: Option<Format>) -> Result<Value> {
    if value.as_string_bytes().is_some() {
        return Value::from_bson(value.clone());
    }
    let text = match value {
        Bson::Boolean(value) => value.to_string(),
        Bson::Int32(value) => value.to_string(),
        Bson::Int64(value) => value.to_string(),
        Bson::Double(value) => format_double(*value),
        Bson::Decimal128(value) => value.to_string(),
        Bson::ObjectId(value) => value.to_hex(),
        Bson::DateTime(value) => super::super::string_format::date(value.timestamp_millis(), true)?,
        Bson::Binary(value) => {
            return binary_string(
                value,
                format.ok_or_else(|| {
                    failure(
                        4341115,
                        "Format must be speficied when converting from 'binData' to 'string'",
                    )
                })?,
            )
        }
        _ => return Err(unsupported(bson_type_name(value), "string")),
    };
    Value::from_bson(Bson::String(text))
}

fn binary_string(value: &Binary, format: Format) -> Result<Value> {
    let bytes = binary_bytes(value);
    let uuid = value.subtype == BinarySubtype::Uuid && value.bytes.len() == 16;
    let failure = |reason: &str| {
        crate::error::Error::new(
            241,
            "ConversionFailure",
            format!(
                "Failed to convert 'BinData({}, \"{}\")' to string in $convert with no onError value: {reason}",
                u8::from(value.subtype),
                encode_hex(&bytes),
            ),
        )
    };
    let length = match format {
        Format::Auto if uuid => 36,
        Format::Auto | Format::Base64 => bytes.len().div_ceil(3) * 4,
        Format::Base64Url => (bytes.len() * 4).div_ceil(3),
        Format::Hex => bytes.len() * 2,
        Format::Utf8 => {
            validate_utf8(&bytes)
                .map_err(|_| failure("BinData does not represent a valid UTF-8 string"))?;
            bytes.len()
        }
        Format::Uuid if uuid => 36,
        Format::Uuid => return Err(failure("BinData does not represent a valid UUID")),
    };
    // A converted string is a classic Value even when its parent only inspects
    // its length. This failure remains catchable by the surrounding $convert.
    if length >= crate::MAX_BSON_BYTES {
        return Err(failure(&format!(
            "RCString too large. Requires size={length} < limit={}",
            crate::MAX_BSON_BYTES,
        )));
    }
    let text = match format {
        Format::Auto if uuid => uuid_string(&bytes),
        Format::Auto | Format::Base64 => general_purpose::STANDARD.encode(&bytes),
        Format::Base64Url => general_purpose::URL_SAFE_NO_PAD.encode(&bytes),
        Format::Hex => encode_hex(&bytes),
        Format::Utf8 => return Value::from_bson(Bson::from_string_bytes(bytes.into_owned())),
        Format::Uuid => uuid_string(&bytes),
    };
    Value::from_bson(Bson::String(text))
}

fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut text = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        text.push(DIGITS[usize::from(byte >> 4)] as char);
        text.push(DIGITS[usize::from(byte & 15)] as char);
    }
    text
}

fn format_double(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .into();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if (-4..16).contains(&exponent) {
        value.to_string()
    } else {
        format!("{mantissa}e{exponent:+03}")
    }
}

fn date(value: &Bson) -> Result<DateTime> {
    Ok(match value {
        Bson::DateTime(value) => *value,
        Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            DateTime::from_millis(integer(value, false)?)
        }
        Bson::Timestamp(value) => DateTime::from_millis(i64::from(value.time) * 1000),
        Bson::ObjectId(value) => value.timestamp(),
        value if value.as_string_bytes().is_some() => calendar::parse(text(value)?)?,
        _ => return Err(unsupported(bson_type_name(value), "date")),
    })
}

fn binary_subtype(subtype: &Value) -> Result<i32> {
    let scalar = subtype
        .scalar()
        .filter(|n| crate::compare::rank(n) == 10)
        .ok_or_else(|| {
            failure(
                4341108,
                format!(
                    "For BinData, $convert's 'subtype' argument must be a number, but is {}",
                    type_name(Some(subtype))
                ),
            )
        })?;
    let subtype =
        i32::try_from(crate::key::numeric_integer(scalar)?.ok_or_else(|| error(4341106))?)
            .map_err(|_| error(4341106))?;
    if !matches!(subtype,0..=9 | 128..=255) {
        return Err(failure(4341107, format!("In $convert, numeric value for 'subtype' does not correspond to a BinData type: {subtype}")));
    }
    match subtype {
        2 => return Err(error(13016800)),
        6 => return Err(error(13016801)),
        7 => return Err(error(12910300)),
        _ => (),
    }
    Ok(subtype)
}

fn binary(value: &Bson, subtype: &Value, format: Option<Format>) -> Result<Bson> {
    let input = value.as_string_bytes();
    let format = if input.is_some() {
        Some(format.ok_or_else(|| {
            failure(
                4341115,
                "Format must be speficied when converting from 'string' to 'binData'",
            )
        })?)
    } else {
        format
    };
    if input.is_none() && !matches!(value, Bson::Binary(_)) {
        return Err(unsupported(bson_type_name(value), "binData"));
    }
    let subtype = binary_subtype(subtype)?;
    if matches!(value, Bson::Binary(_)) {
        return Ok(value.clone());
    }
    let format = format.unwrap();
    let input = input.unwrap();
    let invalid = |reason: &str| diagnostic::parse("BinData", input, reason);
    if matches!(format, Format::Uuid) != (subtype == 4) {
        return Err(invalid(
            "Only the 'uuid' format is allowed with the UUID subtype",
        ));
    }
    let bytes = match format {
        Format::Base64 => general_purpose::GeneralPurpose::new(
            &alphabet::STANDARD,
            general_purpose::PAD.with_decode_allow_trailing_bits(true),
        )
        .decode(input)
        .map_err(|_| diagnostic::base64(input, false))?,
        Format::Base64Url => general_purpose::GeneralPurpose::new(
            &alphabet::URL_SAFE,
            general_purpose::NO_PAD
                .with_decode_padding_mode(DecodePaddingMode::Indifferent)
                .with_decode_allow_trailing_bits(true),
        )
        .decode(input)
        .map_err(|_| diagnostic::base64(input, true))?,
        Format::Hex => decode_hex(input).map_err(|_| {
            if !input.len().is_multiple_of(2) {
                invalid("Hex blob with odd digit count")
            } else {
                let bad = input.iter().find(|v| !v.is_ascii_hexdigit()).unwrap();
                invalid(&format!(
                    "The character \\x{bad:02x} failed to parse from hex."
                ))
            }
        })?,
        Format::Utf8 => {
            validate_utf8(input)?;
            input.to_vec()
        }
        Format::Uuid => {
            if input.len() != 36 || ![8, 13, 18, 23].iter().all(|n| input[*n] == b'-') {
                return Err(diagnostic::uuid(input));
            }
            decode_hex(
                &input
                    .iter()
                    .enumerate()
                    .filter_map(|(n, b)| (![8, 13, 18, 23].contains(&n)).then_some(*b))
                    .collect::<Vec<_>>(),
            )
            .map_err(|_| diagnostic::uuid(input))?
        }
        Format::Auto => return Err(invalid("Invalid format 'auto'")),
    };
    if matches!(subtype, 3 | 5) && bytes.len() != 16 {
        return Err(failure(
            13016802,
            format!("$convert to BinData subtype {subtype} requires exactly 16 bytes"),
        ));
    }
    Ok(Bson::Binary(Binary {
        subtype: BinarySubtype::from(subtype as u8),
        bytes,
    }))
}

fn decode_hex(input: &[u8]) -> Result<Vec<u8>> {
    if !input.len().is_multiple_of(2) {
        return Err(error(241));
    }
    input
        .chunks_exact(2)
        .map(|pair| {
            let digit = |v: u8| (v as char).to_digit(16).ok_or_else(|| error(241));
            Ok(((digit(pair[0])? << 4) | digit(pair[1])?) as u8)
        })
        .collect()
}

fn uuid_string(bytes: &[u8]) -> String {
    let mut result = String::new();
    for (index, byte) in bytes.iter().enumerate() {
        if [4, 6, 8, 10].contains(&index) {
            result.push('-');
        }
        result.push_str(&format!("{byte:02x}"));
    }
    result
}

fn binary_bytes(value: &Binary) -> Cow<'_, [u8]> {
    if value.subtype == BinarySubtype::BinaryOld {
        let mut bytes = Vec::with_capacity(value.bytes.len() + 4);
        bytes.extend_from_slice(&(value.bytes.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&value.bytes);
        Cow::Owned(bytes)
    } else {
        Cow::Borrowed(&value.bytes)
    }
}

// Conversion validates byte structure, admitting some noncanonical encodings.
fn validate_utf8(mut bytes: &[u8]) -> Result<()> {
    while let Some(first) = bytes.first() {
        let width = match first {
            0..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(error(241)),
        };
        let sequence = bytes.get(..width).ok_or_else(|| error(241))?;
        if sequence[1..].iter().any(|byte| byte & 0xc0 != 0x80) {
            return Err(error(241));
        }
        bytes = &bytes[width..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_relabels_existing_binary_bytes_and_preserves_the_old_length_prefix() -> Result<()> {
        use crate::expression::{Context, Expression};
        use bson::doc;

        let cast = |source, bytes: Vec<u8>, tag| {
            let input = Value::from_bson(Bson::Binary(Binary {
                subtype: source,
                bytes,
            }))?;
            let target = Target {
                kind: 5,
                subtype: Value::int32(tag),
            };
            convert(&input, target, None)?.materialize(1024)
        };
        assert_eq!(
            cast(BinarySubtype::BinaryOld, vec![53, 24, 12], 194)?,
            Bson::Binary(Binary {
                subtype: BinarySubtype::UserDefined(194),
                bytes: vec![3, 0, 0, 0, 53, 24, 12]
            })
        );
        let uuid: Vec<u8> = (33..49).collect();
        let expression = Expression::parse(&doc! {"$toUUID":"$token"}.into(), &Context::default())?
            .optimize()?;
        let root = Value::from_document(doc! {
            "token":Binary { subtype: BinarySubtype::Generic, bytes: uuid.clone() }
        })?;
        let alias = expression
            .evaluate(&root, None)?
            .unwrap()
            .materialize(1024)?;
        assert_eq!(alias, cast(BinarySubtype::Generic, uuid.clone(), 4)?);
        assert_eq!(
            alias,
            Bson::Binary(Binary {
                subtype: BinarySubtype::Uuid,
                bytes: uuid
            })
        );
        assert_eq!(
            cast(BinarySubtype::Generic, vec![], 97).unwrap_err().code,
            4341107
        );
        Ok(())
    }

    #[test]
    fn convert_checks_the_double_range_before_truncating_to_int32() -> Result<()> {
        let cast = |number| {
            let input = Value::from_bson(Bson::Double(number))?;
            let target = Target {
                kind: 16,
                subtype: Value::int32(0),
            };
            convert(&input, target, None)?.materialize(1024)
        };
        for limit in [i32::MIN, i32::MAX] {
            let edge = f64::from(limit);
            let sign = edge.signum();
            assert_eq!(cast(edge + sign * 0.125).unwrap_err().code, 241);
            assert_eq!(cast(edge)?, Bson::Int32(limit));
            assert_eq!(
                cast(edge - sign * 0.125)?,
                Bson::Int32(limit - limit.signum())
            );
        }
        Ok(())
    }

    #[test]
    fn binary_conversion_retains_existing_subtypes_after_target_validation() -> Result<()> {
        let bytes = (0..16).collect::<Vec<u8>>();
        for (source, target, format) in [
            (BinarySubtype::Generic, 4, Format::Uuid),
            (BinarySubtype::Uuid, 0, Format::Base64),
        ] {
            let input = Bson::Binary(Binary {
                subtype: source,
                bytes: bytes.clone(),
            });
            let subtype = Value::from_bson(Bson::Int32(target))?;
            assert_eq!(binary(&input, &subtype, Some(format))?, input);
            let invalid = Value::from_bson(Bson::Int32(256))?;
            assert!(binary(&input, &invalid, Some(format)).is_err());
        }
        let uuid = binary(
            &Bson::from("00010203-0405-0607-0809-0a0b0c0d0e0f"),
            &Value::from_bson(Bson::Int32(4))?,
            Some(Format::Uuid),
        )?;
        assert_eq!(
            uuid,
            Bson::Binary(Binary {
                subtype: BinarySubtype::Uuid,
                bytes
            })
        );
        Ok(())
    }

    #[test]
    fn int32_conversion_checks_the_truncated_double() -> Result<()> {
        let convert = |number| integer(&Bson::Double(number), true);
        for (limit, direction) in [(i32::MIN, -1.0), (i32::MAX, 1.0)] {
            for fraction in [0.0, 0.5, 0.999] {
                assert_eq!(
                    convert(f64::from(limit) + direction * fraction)?,
                    i64::from(limit)
                );
            }
            assert_eq!(convert(f64::from(limit) + direction).unwrap_err().code, 241);
        }
        for invalid in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY] {
            assert_eq!(convert(invalid).unwrap_err().code, 241);
        }
        assert_eq!(convert(-0.999)?, 0);
        Ok(())
    }
}
