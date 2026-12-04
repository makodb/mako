//! BSON type, remainder and bit tests shared by query consumers.
use crate::error::{Error, Result};
use crate::key::{numeric_integer, numeric_truncated_integer};
use bson::{spec::BinarySubtype, Binary, Bson};

#[derive(Clone)]
pub(crate) struct Types {
    mask: u32,
    explicit: u32,
    numeric_alias: bool,
}

impl Types {
    pub fn parse(value: &Bson) -> Result<Self> {
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        if values.is_empty() {
            return Err(Error::new(
                9,
                "FailedToParse",
                "$type needs at least one type",
            ));
        }
        let mut mask = 0;
        let mut numeric_alias = false;
        for value in values {
            let code = match value {
                Bson::String(name) => match name.as_str() {
                    "number" => {
                        numeric_alias = true;
                        continue;
                    }
                    "double" => 1,
                    "string" => 2,
                    "object" => 3,
                    "array" => 4,
                    "binData" => 5,
                    "undefined" => 6,
                    "objectId" => 7,
                    "bool" => 8,
                    "date" => 9,
                    "null" => 10,
                    "regex" => 11,
                    "dbPointer" => 12,
                    "javascript" => 13,
                    "symbol" => 14,
                    "javascriptWithScope" => 15,
                    "int" => 16,
                    "timestamp" => 17,
                    "long" => 18,
                    "decimal" => 19,
                    "minKey" => -1,
                    "maxKey" => 127,
                    _ => return Err(Error::bad_value(format!("unknown type name: {name}"))),
                },
                Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
                    numeric_integer(value)?
                        .ok_or_else(|| Error::bad_value("invalid numerical type code"))?
                }
                _ => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        "type must be represented as a number or a string",
                    ))
                }
            };
            let bit = match code {
                -1 => 0,
                1..=19 => code as u32,
                127 => 20,
                _ => return Err(Error::bad_value("invalid numerical type code")),
            };
            mask |= 1 << bit;
        }
        Ok(Self {
            mask: mask
                | if numeric_alias {
                    (1 << 1) | (1 << 16) | (1 << 18) | (1 << 19)
                } else {
                    0
                },
            explicit: mask,
            numeric_alias,
        })
    }

    pub fn matches_code(&self, code: u8) -> bool {
        let bit = match code {
            255 => 0,
            127 => 20,
            code => u32::from(code),
        };
        self.mask & (1 << bit) != 0
    }

    pub fn diagnostic(&self) -> bson::Document {
        let mut values = Vec::new();
        if self.numeric_alias {
            values.push(Bson::String("number".into()));
        }
        for bit in 0..=20 {
            if self.explicit & (1 << bit) != 0 {
                values.push(Bson::Int32(match bit {
                    0 => -1,
                    20 => 127,
                    value => value,
                }));
            }
        }
        values
            .into_iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect()
    }
}

#[derive(Clone)]
pub(crate) struct Modulo {
    divisor: i64,
    remainder: i64,
}

impl Modulo {
    pub fn explain_document(&self) -> bson::Document {
        bson::doc! {"$mod":[self.divisor, self.remainder]}
    }

    pub fn diagnostic(&self, output: &mut Vec<u8>) {
        output.extend_from_slice(
            format!("mod {} % x == {}", self.divisor, self.remainder).as_bytes(),
        );
    }

    pub fn predicate_identity(&self) -> Vec<u8> {
        let mut output = self.divisor.to_le_bytes().to_vec();
        output.extend(self.remainder.to_le_bytes());
        output
    }

    pub fn parse(value: &Bson) -> Result<Self> {
        let values = value
            .as_array()
            .filter(|values| values.len() == 2)
            .ok_or_else(|| Error::bad_value("$mod needs an array with two numbers"))?;
        let divisor = numeric_truncated_integer(&values[0])?
            .filter(|value| *value != 0)
            .ok_or_else(|| Error::bad_value("invalid $mod divisor"))?;
        let remainder = numeric_truncated_integer(&values[1])?
            .ok_or_else(|| Error::bad_value("invalid $mod remainder"))?;
        Ok(Self { divisor, remainder })
    }

    pub fn matches(&self, value: &Bson) -> Result<bool> {
        Ok(numeric_truncated_integer(value)?
            .is_some_and(|value| value.wrapping_rem(self.divisor) == self.remainder))
    }
}

#[derive(Clone)]
pub(crate) struct Bits {
    mask: BitMask,
    // Numeric values sign-extend at bit 63. All higher requested bits therefore
    // test the same sign bit; no large bitmap is needed for numeric matching.
    numeric_mask: u64,
    all: bool,
    set: bool,
}

#[derive(Clone)]
enum BitMask {
    Bytes(Vec<u8>),
    Positions(Vec<u32>),
}

impl Bits {
    pub fn explain_document(&self) -> bson::Document {
        let name = match (self.all, self.set) {
            (true, true) => "$bitsAllSet",
            (true, false) => "$bitsAllClear",
            (false, true) => "$bitsAnySet",
            (false, false) => "$bitsAnyClear",
        };
        let positions: Vec<i64> = match &self.mask {
            BitMask::Positions(values) => values.iter().map(|value| i64::from(*value)).collect(),
            BitMask::Bytes(bytes) => bytes
                .iter()
                .enumerate()
                .flat_map(|(index, byte)| {
                    (0..8)
                        .filter(move |bit| byte & (1 << bit) != 0)
                        .map(move |bit| index as i64 * 8 + bit)
                })
                .collect(),
        };
        bson::doc! {name:positions}
    }

    pub fn diagnostic(&self, output: &mut Vec<u8>) {
        let name = match (self.all, self.set) {
            (true, true) => "$bitsAllSet",
            (true, false) => "$bitsAllClear",
            (false, true) => "$bitsAnySet",
            (false, false) => "$bitsAnyClear",
        };
        output.extend_from_slice(name.as_bytes());
        output.extend_from_slice(b": [");
        let positions: Vec<u32> = match &self.mask {
            BitMask::Positions(values) => values.clone(),
            BitMask::Bytes(bytes) => bytes
                .iter()
                .enumerate()
                .flat_map(|(index, byte)| {
                    (0..8)
                        .filter(move |bit| byte & (1 << bit) != 0)
                        .map(move |bit| index as u32 * 8 + bit)
                })
                .collect(),
        };
        for (index, value) in positions.iter().enumerate() {
            if index != 0 {
                output.extend_from_slice(b", ");
            }
            output.extend_from_slice(value.to_string().as_bytes());
        }
        output.push(b']');
    }

    pub fn position_order(&self) -> u8 {
        u8::from(!self.all) * 2 + u8::from(!self.set)
    }

    pub fn parse(operator: &str, value: &Bson) -> Result<Self> {
        let mask = match value {
            Bson::Array(values) => {
                let mut positions = Vec::with_capacity(values.len());
                for value in values {
                    let position = numeric_integer(value)?
                        .filter(|position| (0..=i64::from(i32::MAX)).contains(position))
                        .ok_or_else(|| Error::bad_value("invalid bit position"))?;
                    positions.push(position as u32);
                }
                BitMask::Positions(positions)
            }
            Bson::Binary(binary) => {
                let mut bytes = Vec::with_capacity(binary_length(binary));
                if binary.subtype == BinarySubtype::BinaryOld {
                    bytes.extend_from_slice(&(binary.bytes.len() as u32).to_le_bytes());
                }
                bytes.extend_from_slice(&binary.bytes);
                BitMask::Bytes(bytes)
            }
            Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
                let number = numeric_integer(value)?
                    .filter(|value| *value >= 0)
                    .ok_or_else(|| {
                        Error::new(9, "FailedToParse", "bit mask must be a nonnegative i64")
                    })?;
                BitMask::Bytes(number.to_le_bytes().to_vec())
            }
            _ => {
                return Err(Error::bad_value(
                    "bit mask needs an array, number or binary",
                ))
            }
        };
        let mut numeric_mask = 0u64;
        match &mask {
            BitMask::Positions(positions) => {
                for position in positions {
                    numeric_mask |= 1 << (*position).min(63);
                }
            }
            BitMask::Bytes(bytes) => {
                for (index, byte) in bytes.iter().enumerate() {
                    if index < 8 {
                        numeric_mask |= u64::from(*byte) << (index * 8);
                    } else if *byte != 0 {
                        numeric_mask |= 1 << 63;
                    }
                }
            }
        }
        Ok(Self {
            mask,
            numeric_mask,
            all: matches!(operator, "$bitsAllSet" | "$bitsAllClear"),
            set: matches!(operator, "$bitsAllSet" | "$bitsAnySet"),
        })
    }

    fn matches_word(&self, value: u64, mask: u64) -> bool {
        let wanted = (if self.set { value } else { !value }) & mask;
        if self.all {
            wanted == mask
        } else {
            wanted != 0
        }
    }

    pub fn matches(&self, value: &Bson) -> Result<bool> {
        if let Bson::Binary(binary) = value {
            match &self.mask {
                BitMask::Bytes(bytes) => {
                    for (index, byte) in bytes.iter().enumerate() {
                        if self
                            .matches_word(u64::from(binary_byte(binary, index)), u64::from(*byte))
                            != self.all
                        {
                            return Ok(!self.all);
                        }
                    }
                }
                BitMask::Positions(positions) => {
                    for position in positions {
                        let byte = binary_byte(binary, (*position / 8) as usize);
                        let is_set = byte & (1 << (position % 8)) != 0;
                        if (is_set == self.set) != self.all {
                            return Ok(!self.all);
                        }
                    }
                }
            }
            Ok(self.all)
        } else {
            Ok(numeric_integer(value)?
                .is_some_and(|value| self.matches_word(value as u64, self.numeric_mask)))
        }
    }
}

fn binary_length(value: &Binary) -> usize {
    value.bytes.len()
        + if value.subtype == BinarySubtype::BinaryOld {
            4
        } else {
            0
        }
}

fn binary_byte(value: &Binary, index: usize) -> u8 {
    // The legacy binary subtype's embedded length is part of the bit string.
    let index = if value.subtype == BinarySubtype::BinaryOld {
        if index < 4 {
            return (value.bytes.len() as u32).to_le_bytes()[index];
        }
        index - 4
    } else {
        index
    };
    value.bytes.get(index).copied().unwrap_or(0)
}
