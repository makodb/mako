//! Text conversions retain decimal truncation and binary parser range checks.
use super::{error, Result};
use bson::Decimal128;
use num_bigint::BigUint;

fn unsigned(text: &str) -> (&str, bool) {
    if let Some(text) = text.strip_prefix('-') {
        (text, true)
    } else {
        (text.strip_prefix('+').unwrap_or(text), false)
    }
}

fn exponent(text: &str) -> Result<i64> {
    let (digits, negative) = unsigned(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(error(241));
    }
    let value = digits.bytes().fold(0i64, |v, b| {
        (v * 10 + i64::from(b - b'0')).min(1_000_000_000)
    });
    Ok(if negative { -value } else { value })
}

pub(super) fn decimal(text: &str) -> Result<Decimal128> {
    let invalid = || {
        super::diagnostic::number(
            text,
            if text.is_empty() {
                "Empty string"
            } else {
                "Failed to parse string to decimal"
            },
        )
    };
    let (body, negative) = unsigned(text);
    if matches!(
        body.to_ascii_lowercase().as_str(),
        "nan" | "inf" | "infinity"
    ) {
        return text.parse().map_err(|_| invalid());
    }
    let (mantissa, mut scale) = match body.split_once(['e', 'E']) {
        Some((mantissa, scale)) => (mantissa, exponent(scale).map_err(|_| invalid())?),
        None => (body, 0),
    };
    let mut digits = String::new();
    let mut dot = false;
    for byte in mantissa.bytes() {
        if byte == b'.' && !dot {
            dot = true;
        } else if byte.is_ascii_digit() {
            digits.push(char::from(byte));
            scale -= i64::from(dot);
        } else {
            return Err(invalid());
        }
    }
    if digits.is_empty() {
        return Err(invalid());
    }
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        scale = scale.clamp(-6176, 6111);
        return format!("{}0E{scale}", if negative { "-" } else { "" })
            .parse()
            .map_err(|_| invalid());
    }
    let mut coefficient = significant[..significant.len().min(34)].to_owned();
    scale += significant.len().saturating_sub(34) as i64;
    if scale < -6176 {
        let discard = (-6176 - scale) as usize;
        if discard >= coefficient.len()
            || coefficient[coefficient.len() - discard..]
                .bytes()
                .any(|b| b != b'0')
        {
            return Err(super::diagnostic::number(
                text,
                "Conversion from string to decimal would underflow",
            ));
        }
        coefficient.truncate(coefficient.len() - discard);
        scale = -6176;
    }
    if scale > 6111 {
        let zeros = (scale - 6111) as usize;
        if coefficient.len() + zeros > 34 {
            return Err(super::diagnostic::number(
                text,
                "Conversion from string to decimal would overflow",
            ));
        }
        coefficient.extend(std::iter::repeat_n('0', zeros));
        scale = 6111;
    }
    format!("{}{coefficient}E{scale}", if negative { "-" } else { "" })
        .parse()
        .map_err(|_| invalid())
}

pub(super) fn double(text: &str) -> Result<f64> {
    if text.starts_with("0x") || text.trim() != text {
        return Err(super::diagnostic::float_text(text));
    }
    let (body, negative) = unsigned(text);
    let lower = body.to_ascii_lowercase();
    if let Some(payload) = lower.strip_prefix("nan(").and_then(|v| v.strip_suffix(')')) {
        if !payload
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || v == b'_')
        {
            return Err(super::diagnostic::float_text(text));
        }
        let (digits, radix) = if let Some(v) = payload.strip_prefix("0x") {
            (v, 16)
        } else if payload.starts_with('0') {
            (payload, 8)
        } else {
            (payload, 10)
        };
        let number = if !digits.is_empty() && digits.chars().all(|v| v.is_digit(radix)) {
            u64::from_str_radix(digits, radix).map_err(|_| super::diagnostic::float_text(text))?
        } else {
            0
        };
        return Ok(f64::from_bits(
            (u64::from(negative) << 63) | 0x7ff8_0000_0000_0000 | (number & 0x000f_ffff_ffff_ffff),
        ));
    }
    if let Some(hex) = lower.strip_prefix("0x") {
        return hexadecimal(hex, negative).map_err(|_| super::diagnostic::float_text(text));
    }
    let number = text
        .parse::<f64>()
        .map_err(|_| super::diagnostic::float_text(text))?;
    if matches!(lower.as_str(), "nan" | "inf" | "infinity") {
        return Ok(number);
    }
    let nonzero = body
        .split(['e', 'E'])
        .next()
        .unwrap_or("")
        .bytes()
        .any(|b| matches!(b, b'1'..=b'9'));
    if !number.is_finite() || number.is_subnormal() || (number == 0.0 && nonzero) {
        return Err(super::diagnostic::number(text, "Out of range"));
    }
    Ok(number)
}

fn hexadecimal(text: &str, negative: bool) -> Result<f64> {
    let (mantissa, mut scale) = match text.split_once('p') {
        Some((mantissa, scale)) => (mantissa, exponent(scale)?),
        None => (text, 0),
    };
    let mut digits = String::new();
    let mut dot = false;
    for byte in mantissa.bytes() {
        if byte == b'.' && !dot {
            dot = true;
        } else if byte.is_ascii_hexdigit() {
            digits.push(char::from(byte));
            scale -= i64::from(dot) * 4;
        } else {
            return Err(error(241));
        }
    }
    let coefficient = BigUint::parse_bytes(digits.as_bytes(), 16).ok_or_else(|| error(241))?;
    let sign = u64::from(negative) << 63;
    if coefficient == BigUint::from(0u8) {
        return Ok(f64::from_bits(sign));
    }
    let high = coefficient.bits() as i64 - 1 + scale;
    if !(-1075..=1023).contains(&high) {
        return Err(error(241));
    }
    let retained_scale = (high - 52).max(-1074);
    let shift = retained_scale - scale;
    let mut rounded = if shift <= 0 {
        &coefficient << (-shift) as usize
    } else {
        &coefficient >> shift as usize
    };
    let mut inexact = false;
    if shift > 0 {
        let remainder = &coefficient - (&rounded << shift as usize);
        inexact = remainder != BigUint::from(0u8);
        if shift <= coefficient.bits() as i64 + 1 {
            let half = BigUint::from(1u8) << (shift - 1) as usize;
            if remainder > half || (remainder == half && rounded.bit(0)) {
                rounded += 1u8;
            }
        }
    }
    if high < -1022 && inexact {
        return Err(error(241));
    }
    let significand = rounded.to_u64_digits().first().copied().unwrap_or(0);
    let result = if high < -1022 {
        f64::from_bits(sign | significand)
    } else {
        let carry = significand >= 1u64 << 53;
        let high = high + i64::from(carry);
        if high > 1023 {
            return Err(error(241));
        }
        let significand = if carry { significand >> 1 } else { significand };
        f64::from_bits(sign | (((high + 1023) as u64) << 52) | (significand & ((1u64 << 52) - 1)))
    };
    if !result.is_finite() {
        return Err(error(241));
    }
    Ok(result)
}
