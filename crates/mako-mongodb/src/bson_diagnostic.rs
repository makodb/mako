//! BSON's abbreviated diagnostic representation. This is byte text, not JSON:
//! strings are unescaped, and abbreviation can split a UTF-8 sequence.
use crate::error::Result;
use bson::{spec::BinarySubtype, Bson, Document};

pub(crate) fn document(output: &mut Vec<u8>, value: &Document) -> Result<()> {
    object(output, value, 0)
}

/// A BSON array's object representation uses numeric element names.
pub(crate) fn array_object(output: &mut Vec<u8>, values: &[Bson]) -> Result<()> {
    output.push(b'{');
    for (index, value) in values.iter().enumerate() {
        output.extend_from_slice(if index == 0 { b" " } else { b", " });
        output.extend_from_slice(index.to_string().as_bytes());
        output.extend_from_slice(b": ");
        element(output, value, 0)?;
    }
    if !values.is_empty() {
        output.push(b' ');
    }
    output.push(b'}');
    Ok(())
}

pub(crate) fn value(output: &mut Vec<u8>, value: &Bson) -> Result<()> {
    element(output, value, 0)
}

fn object(output: &mut Vec<u8>, value: &Document, depth: usize) -> Result<()> {
    output.push(b'{');
    for (index, (name, value)) in value.iter().enumerate() {
        output.extend_from_slice(if index == 0 { b" " } else { b", " });
        if depth > 100 {
            output.extend_from_slice(b"...");
        } else {
            output.extend_from_slice(name.as_bytes());
            output.extend_from_slice(b": ");
            element(output, value, depth)?;
        }
    }
    if !value.is_empty() {
        output.push(b' ');
    }
    output.push(b'}');
    Ok(())
}

fn abbreviated(output: &mut Vec<u8>, bytes: &[u8], threshold: usize, prefix: usize) {
    if bytes.len() > threshold {
        output.extend_from_slice(&bytes[..prefix]);
        output.extend_from_slice(b"...");
    } else {
        output.extend_from_slice(bytes);
    }
}

fn hex(output: &mut Vec<u8>, bytes: &[u8]) {
    const DIGITS: &[u8] = b"0123456789ABCDEF";
    for byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize]);
        output.push(DIGITS[(byte & 15) as usize]);
    }
}

fn general(value: f64, digits: usize) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-inf"
        } else {
            "inf"
        }
        .to_owned();
    }
    let scientific = format!("{value:.precision$e}", precision = digits - 1);
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if !(-4..digits as i32).contains(&exponent) {
        format!(
            "{}e{exponent:+03}",
            mantissa.trim_end_matches('0').trim_end_matches('.')
        )
    } else {
        let fixed = format!(
            "{value:.precision$}",
            precision = (digits as i32 - 1 - exponent) as usize
        );
        if fixed.contains('.') {
            fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            fixed
        }
    }
}

pub(crate) fn stream_double(value: f64) -> String {
    general(value, 6)
}

fn double(value: f64) -> String {
    let mut result = general(value, 16);
    if !result.contains(['.', 'E', 'N']) {
        result.push_str(".0");
    }
    result
}

pub(crate) fn shared(
    output: &mut Vec<u8>,
    value: &crate::expression_value::Value,
    compact: bool,
) -> Result<()> {
    shared_at(output, value, compact, 0, true)
}

pub(crate) fn shared_element(
    output: &mut Vec<u8>,
    value: &crate::expression_value::Value,
) -> Result<()> {
    shared_at(output, value, false, 0, false)
}

fn shared_at(
    output: &mut Vec<u8>,
    value: &crate::expression_value::Value,
    compact: bool,
    depth: usize,
    document_root: bool,
) -> Result<()> {
    use crate::expression_value::Data;
    if !compact && depth > 100 {
        output.extend_from_slice(b"...");
        return Ok(());
    }
    match value.data() {
        Data::Missing => output.extend_from_slice(b"MISSING"),
        Data::Object { fields, .. } => {
            let level = depth + usize::from(!document_root);
            output.push(b'{');
            for (index, (name, value)) in fields.iter().enumerate() {
                if index != 0 {
                    output.extend_from_slice(b", ");
                } else if !compact {
                    output.push(b' ');
                }
                if !compact && level > 100 {
                    output.extend_from_slice(b"...");
                    continue;
                }
                output.extend_from_slice(name.as_bytes());
                output.extend_from_slice(b": ");
                shared_at(output, value, compact, level, false)?;
            }
            if !compact && !fields.is_empty() {
                output.push(b' ');
            }
            output.push(b'}');
        }
        Data::Array(values) => {
            output.push(b'[');
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.extend_from_slice(b", ");
                } else if !compact {
                    output.push(b' ');
                }
                shared_at(output, value, compact, depth + 1, false)?;
            }
            if !compact && !values.is_empty() {
                output.push(b' ');
            }
            output.push(b']');
        }
        Data::Scalar(value) if compact => match value {
            Bson::RawLegacy(value) => legacy(output, value, true)?,
            Bson::Double(value) => {
                if value.is_nan() && value.is_sign_negative() {
                    output.push(b'-');
                }
                output.extend_from_slice(general(*value, 6).as_bytes());
            }
            Bson::String(_) | Bson::RawString(_) => {
                output.push(b'"');
                output.extend_from_slice(value.as_string_bytes().unwrap());
                output.push(b'"');
            }
            Bson::ObjectId(value) => output.extend_from_slice(value.to_hex().as_bytes()),
            Bson::Symbol(value) => {
                output.extend_from_slice(b"Symbol(\"");
                output.extend_from_slice(value.as_bytes());
                output.extend_from_slice(b"\")");
            }
            Bson::JavaScriptCode(value) => {
                output.extend_from_slice(b"Code(\"");
                output.extend_from_slice(value.as_bytes());
                output.extend_from_slice(b"\")");
            }
            Bson::DbPointer(_) => {
                let encoded = crate::codec::encode(&bson::doc! {"": value.clone()})?;
                let length = u32::from_le_bytes(encoded[6..10].try_into().unwrap()) as usize;
                output.extend_from_slice(b"DBRef(\"");
                output.extend_from_slice(&encoded[10..9 + length]);
                output.extend_from_slice(b"\", ");
                for byte in &encoded[10 + length..encoded.len() - 1] {
                    output.extend_from_slice(format!("{byte:02x}").as_bytes());
                }
                output.push(b')');
            }
            Bson::DateTime(value) => output.extend_from_slice(
                crate::expression::diagnostic_date(value.timestamp_millis()).as_bytes(),
            ),
            Bson::Binary(value) => {
                output.extend_from_slice(
                    format!("BinData({}, \"", u8::from(value.subtype)).as_bytes(),
                );
                if value.subtype == BinarySubtype::BinaryOld {
                    hex(output, &(value.bytes.len() as u32).to_le_bytes());
                }
                hex(output, &value.bytes);
                output.extend_from_slice(b"\")");
            }
            Bson::JavaScriptCodeWithScope(value) => {
                output.extend_from_slice(b"CodeWScope(\"");
                output.extend_from_slice(value.code.as_bytes());
                output.extend_from_slice(b"\", ");
                object(output, &value.scope, 0)?;
                output.push(b')');
            }
            _ => element(output, value, 0)?,
        },
        Data::Scalar(value) => element(output, value, depth)?,
    }
    Ok(())
}

fn element(output: &mut Vec<u8>, value: &Bson, depth: usize) -> Result<()> {
    if depth > 100 {
        output.extend_from_slice(b"...");
        return Ok(());
    }
    match value {
        Bson::RawLegacy(value) => legacy(output, value, false)?,
        Bson::Double(number) => output.extend_from_slice(double(*number).as_bytes()),
        Bson::Int32(number) => output.extend_from_slice(number.to_string().as_bytes()),
        Bson::Int64(number) => output.extend_from_slice(number.to_string().as_bytes()),
        Bson::Decimal128(number) => output.extend_from_slice(number.to_string().as_bytes()),
        Bson::String(_) | Bson::RawString(_) | Bson::Symbol(_) => {
            let bytes = match value {
                Bson::Symbol(text) => text.as_bytes(),
                _ => value.as_string_bytes().unwrap(),
            };
            output.push(b'"');
            abbreviated(output, bytes, 159, 150);
            output.push(b'"');
        }
        Bson::Document(value) => object(output, value, depth + 1)?,
        Bson::Array(values) => {
            output.push(b'[');
            for (index, value) in values.iter().enumerate() {
                output.extend_from_slice(if index == 0 { b" " } else { b", " });
                element(output, value, depth + 1)?;
            }
            if !values.is_empty() {
                output.push(b' ');
            }
            output.push(b']');
        }
        Bson::Binary(value) if value.subtype == BinarySubtype::Uuid && value.bytes.len() == 16 => {
            output.extend_from_slice(b"UUID(\"");
            for (index, byte) in value.bytes.iter().enumerate() {
                if matches!(index, 4 | 6 | 8 | 10) {
                    output.push(b'-');
                }
                output.extend_from_slice(format!("{byte:02x}").as_bytes());
            }
            output.extend_from_slice(b"\")");
        }
        Bson::Binary(value) => {
            output.extend_from_slice(format!("BinData({}, ", u8::from(value.subtype)).as_bytes());
            hex(
                output,
                &value.bytes[..if value.bytes.len() > 80 {
                    70
                } else {
                    value.bytes.len()
                }],
            );
            if value.bytes.len() > 80 {
                output.extend_from_slice(b"...");
            }
            output.push(b')');
        }
        Bson::ObjectId(value) => {
            output.extend_from_slice(format!("ObjectId('{}')", value.to_hex()).as_bytes())
        }
        Bson::Boolean(value) => output.extend_from_slice(if *value { b"true" } else { b"false" }),
        Bson::DateTime(value) => {
            output.extend_from_slice(format!("new Date({})", value.timestamp_millis()).as_bytes())
        }
        Bson::Timestamp(value) => output.extend_from_slice(
            format!("Timestamp({}, {})", value.time, value.increment).as_bytes(),
        ),
        Bson::RegularExpression(value) => {
            output.push(b'/');
            output.extend_from_slice(value.pattern.as_bytes());
            output.push(b'/');
            output.extend_from_slice(value.options.as_bytes());
        }
        Bson::JavaScriptCode(value) => abbreviated(output, value.as_bytes(), 79, 70),
        Bson::JavaScriptCodeWithScope(value) => {
            output.extend_from_slice(b"CodeWScope( ");
            output.extend_from_slice(value.code.split('\0').next().unwrap().as_bytes());
            output.extend_from_slice(b", ");
            object(output, &value.scope, 0)?;
            output.push(b')');
        }
        Bson::DbPointer(_) => {
            let encoded = crate::codec::encode(&bson::doc! {"": value.clone()})?;
            let length = u32::from_le_bytes(encoded[6..10].try_into().unwrap()) as usize;
            output.extend_from_slice(b"DBRef('");
            let namespace = &encoded[10..9 + length];
            output.extend_from_slice(namespace.split(|byte| *byte == 0).next().unwrap());
            output.extend_from_slice(b"',");
            for byte in &encoded[10 + length..encoded.len() - 1] {
                output.extend_from_slice(format!("{byte:02x}").as_bytes());
            }
            output.push(b')');
        }
        Bson::Undefined => output.extend_from_slice(b"undefined"),
        Bson::Null => output.extend_from_slice(b"null"),
        Bson::MinKey => output.extend_from_slice(b"MinKey"),
        Bson::MaxKey => output.extend_from_slice(b"MaxKey"),
    }
    Ok(())
}

fn legacy(output: &mut Vec<u8>, value: &bson::RawLegacy, compact: bool) -> Result<()> {
    use bson::RawLegacy;
    match value {
        RawLegacy::Symbol(bytes) => {
            output.extend_from_slice(if compact { b"Symbol(\"" } else { b"\"" });
            if compact {
                output.extend_from_slice(bytes);
            } else {
                abbreviated(output, bytes, 159, 150);
            }
            output.extend_from_slice(if compact { b"\")" } else { b"\"" });
        }
        RawLegacy::JavaScriptCode(bytes) => {
            if compact {
                output.extend_from_slice(b"Code(\"");
                output.extend_from_slice(bytes);
                output.extend_from_slice(b"\")");
            } else {
                abbreviated(output, bytes, 79, 70);
            }
        }
        RawLegacy::RegularExpression { pattern, options } => {
            output.push(b'/');
            output.extend_from_slice(pattern);
            output.push(b'/');
            output.extend_from_slice(options);
        }
        RawLegacy::JavaScriptCodeWithScope { code, scope } => {
            output.extend_from_slice(if compact {
                b"CodeWScope(\""
            } else {
                b"CodeWScope( "
            });
            output.extend_from_slice(if compact {
                code
            } else {
                code.split(|byte| *byte == 0).next().unwrap()
            });
            output.extend_from_slice(if compact { b"\", " } else { b", " });
            object(output, scope, 0)?;
            output.push(b')');
        }
        RawLegacy::DbPointer { namespace, id } => {
            output.extend_from_slice(if compact { b"DBRef(\"" } else { b"DBRef('" });
            output.extend_from_slice(if compact {
                namespace
            } else {
                namespace.split(|byte| *byte == 0).next().unwrap()
            });
            output.extend_from_slice(if compact { b"\", " } else { b"'," });
            output.extend_from_slice(id.to_hex().as_bytes());
            output.push(b')');
        }
        RawLegacy::BinaryOld(bytes) => {
            output.extend_from_slice(if compact {
                b"BinData(2, \""
            } else {
                b"BinData(2, "
            });
            let value = if compact {
                bytes.as_slice()
            } else {
                bytes.get(4..).unwrap_or_default()
            };
            hex(
                output,
                &value[..if !compact && value.len() > 80 {
                    70
                } else {
                    value.len()
                }],
            );
            if !compact && value.len() > 80 {
                output.extend_from_slice(b"...");
            }
            output.extend_from_slice(if compact { b"\")" } else { b")" });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn abbreviated_values_match_captured_diagnostics() {
        fn unhex(text: &str) -> Vec<u8> {
            text.as_bytes()
                .chunks_exact(2)
                .map(|part| u8::from_str_radix(std::str::from_utf8(part).unwrap(), 16).unwrap())
                .collect()
        }
        for (index, line) in include_str!("../tests/fixtures/bson_diagnostic.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let (input, expected) = line.split_once('\t').unwrap();
            let input = crate::codec::decode(&unhex(input)).unwrap();
            let mut output = Vec::new();
            super::value(&mut output, &input["v"]).unwrap();
            assert_eq!(output, unhex(expected), "captured row {index}");
        }
    }
}
