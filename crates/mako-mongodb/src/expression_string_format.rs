//! BSON text coercion used by string expressions, including executor differences.
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

pub(super) fn coerce_bytes(value: Option<&Value>, classic: bool) -> Result<Vec<u8>> {
    if let Some(bytes) = value
        .and_then(Value::scalar)
        .and_then(Bson::as_string_bytes)
    {
        return Ok(bytes.to_vec());
    }
    coerce(value, classic).map(String::into_bytes)
}

pub(super) fn find_bytes(input: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    input
        .windows(needle.len())
        .position(|window| window == needle)
}

pub(super) fn coerce(value: Option<&Value>, classic: bool) -> Result<String> {
    let Some(value) = value.filter(|value| !value.is_nullish()) else {
        return Ok(String::new());
    };
    Ok(match value.scalar() {
        Some(Bson::String(text) | Bson::Symbol(text)) => text.clone(),
        Some(Bson::JavaScriptCode(text)) if classic => text.clone(),
        Some(Bson::Int32(value)) => value.to_string(),
        Some(Bson::Int64(value)) => value.to_string(),
        Some(Bson::Double(value)) => double(*value),
        Some(Bson::Decimal128(value)) => value.to_string(),
        Some(Bson::DateTime(value)) => date(value.timestamp_millis(), classic)?,
        Some(Bson::Timestamp(value)) if !classic => {
            format!("Timestamp({}, {})", value.time, value.increment)
        }
        Some(Bson::Timestamp(value)) => {
            let (_, month, day) = civil(i64::from(value.time) / 86400);
            let time = value.time % 86400;
            let month = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ][(month - 1) as usize];
            format!(
                "{month} {day:2} {:02}:{:02}:{:02}:{}",
                time / 3600,
                time / 60 % 60,
                time % 60,
                value.increment
            )
        }
        _ => {
            return Err(if classic {
                Error::new(16007, "Location16007", "cannot coerce value to string")
            } else {
                Error::new(
                    7158200,
                    "Location7158200",
                    "case conversion requires a string-compatible value",
                )
            })
        }
    })
}

pub(super) fn double(value: f64) -> String {
    if value.is_nan() {
        return if value.is_sign_negative() {
            "-nan"
        } else {
            "nan"
        }
        .into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-inf"
        } else {
            "inf"
        }
        .into();
    }
    // The server's stream conversion uses six significant decimal digits.
    // Round once in scientific form before selecting fixed/exponent notation.
    let scientific = format!("{value:.5e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if !(-4..6).contains(&exponent) {
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!("{mantissa}e{exponent:+03}");
    }
    let negative = mantissa.starts_with('-');
    let digits = mantissa.trim_start_matches('-').replace('.', "");
    let point = exponent + 1;
    let mut result = if point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else if point as usize >= digits.len() {
        format!("{digits}{}", "0".repeat(point as usize - digits.len()))
    } else {
        format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    };
    if result.contains('.') {
        result.truncate(result.trim_end_matches('0').trim_end_matches('.').len());
    }
    if negative {
        result.insert(0, '-');
    }
    result
}

pub(super) fn date(millis: i64, classic: bool) -> Result<String> {
    let (year, month, day) = civil(millis.div_euclid(86400000));
    if !(0..=9999).contains(&year) {
        let message = format!("Could not convert date to string: date component was outside the supported range of 0-9999: {year}");
        return if classic {
            Err(Error::new(18537, "Location18537", message))
        } else {
            Ok(format!("Location18537: {message}"))
        };
    }
    let time = millis.rem_euclid(86400000);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        time / 3600000,
        time / 60000 % 60,
        time / 1000 % 60,
        time % 1000
    ))
}

// Gregorian 400-year cycles keep the full BSON millisecond range in i64.
fn civil(days: i64) -> (i64, i64, i64) {
    let days = days + 719468;
    let era = days.div_euclid(146097);
    let day_of_era = days.rem_euclid(146097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = march_month + if march_month < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(hex: &str) -> bson::Document {
        let bytes: Vec<_> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn bson_text_matches_captured_reference_formats() {
        for line in include_str!("../tests/fixtures/string_formats.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let columns: Vec<_> = line.split('\t').collect();
            let value = Value::from_bson(decode(columns[0]).remove("v").unwrap()).unwrap();
            let result = coerce(Some(&value), columns[1] != "group");
            if columns[2].len() < 8 {
                assert_eq!(
                    result.unwrap_err().code,
                    columns[2].parse::<i32>().unwrap(),
                    "{line}"
                );
            } else {
                assert_eq!(
                    result.unwrap().to_ascii_lowercase(),
                    decode(columns[2]).get_str("r").unwrap(),
                    "{line}"
                );
            }
        }
    }
}
