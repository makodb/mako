//! Diagnostic messages for conversion failures, before an enclosing
//! expression decides whether to evaluate an onError fallback.
use super::failure;
use crate::{arithmetic::nonfinite, bson_diagnostic::stream_double, error::Error};
use bson::Bson;

pub(super) fn parse(kind: &str, input: &[u8], reason: &str) -> Error {
    let mut problem = failure(241, format!("Failed to parse {kind} '"));
    problem.message.extend_from_slice(input);
    problem
        .message
        .extend_from_slice(b"' in $convert with no onError value: ");
    problem.message.extend_from_slice(reason.as_bytes());
    problem
}

pub(super) fn number(text: &str, reason: &str) -> Error {
    if text.starts_with("0x") {
        return failure(
            241,
            format!("Illegal hexadecimal input in $convert with no onError value: {text}"),
        );
    }
    parse("number", text.as_bytes(), reason)
}

pub(super) fn integer_text(text: &str, problem: &std::num::IntErrorKind) -> Error {
    use std::num::IntErrorKind;
    let reason = match problem {
        IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => "Overflow",
        IntErrorKind::Empty => "No digits",
        _ if matches!(text, "+" | "-") => "No digits",
        _ => "Did not consume whole string.",
    };
    number(text, reason)
}

pub(super) fn float_text(text: &str) -> Error {
    let body = text.strip_prefix(['-', '+']).unwrap_or(text);
    let prefix = body.trim_start_matches('.').as_bytes().first();
    let reason = if text.is_empty() {
        "Empty string"
    } else if text.as_bytes()[0].is_ascii_whitespace() {
        "Leading whitespace"
    } else if prefix.is_some_and(u8::is_ascii_digit)
        || body.get(..3).is_some_and(|head| {
            head.eq_ignore_ascii_case("inf") || head.eq_ignore_ascii_case("nan")
        })
    {
        "Did not consume whole string."
    } else {
        "Did not consume any digits"
    };
    number(text, reason)
}

pub(super) fn object_id(text: &str) -> Error {
    let reason = if text.len() != 24 {
        format!(
            "Invalid string length for parsing to OID, expected 24 but found {}",
            text.len()
        )
    } else {
        let bad = text
            .chars()
            .find(|c| !c.is_ascii_hexdigit())
            .unwrap_or_default();
        format!("Invalid character found in hex string: {bad}")
    };
    parse("objectId", text.as_bytes(), &reason)
}

pub(super) fn overflow(value: &Bson) -> Error {
    // The reference leaves the suffix empty when narrowing a long to int.
    let rendered = match value {
        Bson::Decimal128(n) => n.to_string(),
        Bson::Double(n) => stream_double(*n),
        _ => String::new(),
    };
    failure(
        241,
        format!(
            "Conversion would overflow target type in $convert with no onError value: {rendered}"
        ),
    )
}

pub(super) fn integer(value: &Bson) -> Error {
    let Some(x) = nonfinite(value) else {
        return overflow(value);
    };
    let kind = if x.is_nan() { "NaN" } else { "infinity" };
    failure(
        241,
        format!(
            "Attempt to convert {kind} value to integer type in $convert with no onError value"
        ),
    )
}

pub(super) fn base64(input: &[u8], url: bool) -> Error {
    let reason = if input.len() % 4 == 1 || (!url && !input.len().is_multiple_of(4)) {
        "invalid base64"
    } else {
        "Invalid base64 character"
    };
    parse("BinData", input, reason)
}

pub(super) fn uuid(input: &[u8]) -> Error {
    let mut problem = parse("BinData", input, "Invalid UUID string: ");
    problem.message.extend_from_slice(input);
    problem
}
