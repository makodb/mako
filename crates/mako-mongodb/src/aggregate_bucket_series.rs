//! Boundaries for positive preferred numbers. The series is stored as
//! integer mantissas to preserve the reference's double rounding.
use crate::{
    arithmetic::{as_double, cast_decimal, Binary},
    command::bson_type_name,
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::sync::LazyLock;

// The three dense E series use three significant digits. The E192
// preferred value at step 185 is 920, instead of the geometric 919.
fn e_series<const N: usize>() -> [u16; N] {
    std::array::from_fn(|i| {
        if N == 192 && i == 185 {
            920
        } else {
            (100.0 * 10.0_f64.powf(i as f64 / N as f64)).round() as u16
        }
    })
}

static E48: LazyLock<[u16; 48]> = LazyLock::new(e_series);
static E96: LazyLock<[u16; 96]> = LazyLock::new(e_series);
static E192: LazyLock<[u16; 192]> = LazyLock::new(e_series);

#[derive(Clone, Copy)]
pub(super) enum Series {
    Powers,
    Preferred(&'static [u16]),
}

impl Series {
    pub fn parse(value: &Bson) -> Result<Self> {
        let name = value.as_str().ok_or_else(|| {
            Error::new(
                40261,
                "Location40261",
                format!(
                    "The $bucketAuto 'granularity' field must be a string, but found type: {}",
                    bson_type_name(value)
                ),
            )
        })?;
        Ok(match name {
            "POWERSOF2" => Self::Powers,
            "1-2-5" => Self::Preferred(&[1, 2, 5]),
            "R5" => Self::Preferred(&[10, 16, 25, 40, 63]),
            "R10" => Self::Preferred(&[100, 125, 160, 200, 250, 315, 400, 500, 630, 800]),
            "R20" => Self::Preferred(&[
                100, 112, 125, 140, 160, 180, 200, 224, 250, 280, 315, 355, 400, 450, 500, 560,
                630, 710, 800, 900,
            ]),
            // Follow the 8.0 boundaries, including the R40 gap after 315
            // and the R80 series starting at 103.
            "R40" => Self::Preferred(&[
                100, 106, 112, 118, 125, 132, 140, 150, 160, 170, 180, 190, 200, 212, 224, 236,
                250, 265, 280, 300, 315, 355, 375, 400, 425, 450, 475, 500, 530, 560, 600, 630,
                670, 710, 750, 800, 850, 900, 950,
            ]),
            "R80" => Self::Preferred(&[
                103, 109, 115, 122, 128, 136, 145, 155, 165, 175, 185, 195, 206, 218, 230, 243,
                258, 272, 290, 307, 325, 345, 365, 387, 412, 437, 462, 487, 515, 545, 575, 615,
                650, 690, 730, 775, 825, 875, 925, 975,
            ]),
            "E6" => Self::Preferred(&[10, 15, 22, 33, 47, 68]),
            "E12" => Self::Preferred(&[10, 12, 15, 18, 22, 27, 33, 39, 47, 56, 68, 82]),
            "E24" => Self::Preferred(&[
                10, 11, 12, 13, 15, 16, 18, 20, 22, 24, 27, 30, 33, 36, 39, 43, 47, 51, 56, 62, 68,
                75, 82, 91,
            ]),
            "E48" => Self::Preferred(&*E48),
            "E96" => Self::Preferred(&*E96),
            "E192" => Self::Preferred(&*E192),
            _ => {
                return Err(Error::new(
                    40257,
                    "Location40257",
                    format!("Unknown rounding granularity '{name}'"),
                ))
            }
        })
    }

    pub fn number(key: &Value) -> Result<f64> {
        let kind = match key.data() {
            Data::Missing => "missing",
            Data::Object { .. } => "object",
            Data::Array(_) => "array",
            Data::Scalar(value) => {
                if let Some(n) = as_double(value) {
                    if n.is_nan() {
                        return Err(Error::new(
                            40259,"Location40259",
                            "$bucketAuto can specify a 'granularity' with numeric boundaries only, but found a NaN",
                        ));
                    }
                    if n < 0.0 {
                        return Err(Error::new(
                            40260,"Location40260",
                            "$bucketAuto can specify a 'granularity' with non-negative numbers only, but found a negative number",
                        ));
                    }
                    if !n.is_finite() {
                        return Err(Error::unsupported(
                            "infinite bucket boundaries are not implemented",
                        ));
                    }
                    return Ok(n);
                }
                bson_type_name(value)
            }
        };
        Err(Error::new(
            40258,"Location40258",
            format!("$bucketAuto can specify a 'granularity' with numeric boundaries only, but found a value with type: {kind}"),
        ))
    }

    pub fn round(self, key: &Value, up: bool) -> Result<Value> {
        let n = Self::number(key)?;
        if n == 0.0 {
            return Ok(key.clone());
        }
        let decimal = matches!(key.data(), Data::Scalar(Bson::Decimal128(_)));
        let rounded = match self {
            Self::Powers => {
                let exponent = if up {
                    n.log2().floor() + 1.0
                } else {
                    n.log2().ceil() - 1.0
                };
                if decimal {
                    let base = Bson::Decimal128(cast_decimal(&Bson::Int32(2)));
                    return Value::from_bson(Binary::Pow.apply(
                        &base,
                        &Bson::Int32(exponent as i32),
                        true,
                    )?);
                }
                2.0_f64.powi(exponent as i32)
            }
            Self::Preferred(values) => {
                // Include neighboring decades so exact matches move strictly
                // past this value, even at the end of a series.
                let decade = n.log10().floor() as i32 - values[0].ilog10() as i32;
                let mut candidates = (decade - 1..=decade + 1).flat_map(|power| {
                    let scale = 10.0_f64.powi(power);
                    values.iter().map(move |v| f64::from(*v) * scale)
                });
                if up {
                    candidates.find(|v| *v > n)
                } else {
                    candidates.rfind(|v| *v < n)
                }
                .ok_or_else(|| Error::unsupported("bucket boundary outside supported range"))?
            }
        };
        if !rounded.is_finite() || rounded <= 0.0 || (up && rounded <= n) || (!up && rounded >= n) {
            return Err(Error::unsupported(
                "bucket boundary outside supported range",
            ));
        }
        if decimal {
            return Value::from_bson(Bson::Decimal128(cast_decimal(&Bson::Double(rounded))));
        }
        if matches!(self, Self::Powers) && rounded >= 1.0 && rounded < i64::MAX as f64 {
            if rounded <= f64::from(i32::MAX) {
                return Ok(Value::int32(rounded as i32));
            }
            return Value::from_bson(Bson::Int64(rounded as i64));
        }
        Value::from_bson(Bson::Double(rounded))
    }
}
