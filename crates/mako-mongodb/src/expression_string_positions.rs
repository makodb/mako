//! Byte and code-point offsets, with BSON bounds and executor evaluation order.
use super::{string_format, Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    BytesLength,
    CodePointLength,
    BytesSubstring,
    CodePointSubstring,
    BytesIndex,
    CodePointIndex,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub operands: Vec<Expression>,
    pub classic: bool,
    pub group_key: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::BytesLength => "$strLenBytes",
            Operator::CodePointLength => "$strLenCP",
            Operator::BytesSubstring => "$substrBytes",
            Operator::CodePointSubstring => "$substrCP",
            Operator::BytesIndex => "$indexOfBytes",
            Operator::CodePointIndex => "$indexOfCP",
        }
    }

    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let operator = match name {
            "$strLenBytes" => Operator::BytesLength,
            "$strLenCP" => Operator::CodePointLength,
            "$substr" | "$substrBytes" => Operator::BytesSubstring,
            "$substrCP" => Operator::CodePointSubstring,
            "$indexOfBytes" => Operator::BytesIndex,
            "$indexOfCP" => Operator::CodePointIndex,
            _ => unreachable!("registered string position expression"),
        };
        let operands = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        }
        .iter()
        .map(|value| Expression::parse(value, context))
        .collect::<Result<Vec<_>>>()?;
        let arity = match operator {
            Operator::BytesLength | Operator::CodePointLength => 1..=1,
            Operator::BytesSubstring | Operator::CodePointSubstring => 3..=3,
            _ => 2..=4,
        };
        if !arity.contains(&operands.len()) {
            return Err(error(if *arity.start() == 2 { 28667 } else { 16020 }));
        }
        Ok(Self {
            operator,
            operands,
            classic: true,
            group_key: false,
        })
    }

    pub fn requires_classic(&self) -> bool {
        matches!(
            self.operator,
            Operator::CodePointLength | Operator::BytesSubstring | Operator::CodePointSubstring
        )
    }

    pub fn is_constant(&self) -> bool {
        self.operands.iter().all(Expression::is_constant)
    }

    pub fn known_null_result(&self) -> bool {
        matches!(
            self.operator,
            Operator::BytesIndex | Operator::CodePointIndex
        ) && known_null(&self.operands[0])
    }

    pub fn known_missing_initializer(&self) -> bool {
        if !self.known_null_result() {
            return false;
        }
        // A literal null removes the outer binding immediately. A null folded
        // inside another expression retains the ordinary N validator when the
        // remaining search body folds to a constant value or failure first.
        let token = &self.operands[1];
        let invalid_literal = matches!(token, Expression::Constant(value)
            if value.scalar().and_then(Bson::as_string_bytes).is_none());
        let folded_call = (token.is_constant() || known_null(token))
            && self.operands[2..].iter().all(Expression::is_constant);
        matches!(&self.operands[0], Expression::Constant(_)) || !(invalid_literal || folded_call)
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operands = self
            .operands
            .into_iter()
            .map(|operand| operand.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        match self.operator {
            Operator::BytesLength | Operator::CodePointLength => {
                let value = self.operands[0].eval(root, None)?;
                let code = match self.operator {
                    Operator::CodePointLength => 34471,
                    _ if self.classic => 34473,
                    _ => 5155800,
                };
                let text = string(value.as_ref(), code)?;
                let length = if self.operator == Operator::BytesLength {
                    text.len()
                } else {
                    text.iter().filter(|byte| !continuation(**byte)).count()
                };
                let code = match self.operator {
                    Operator::CodePointLength => 34472,
                    _ if self.classic => 34470,
                    _ => 5155801,
                };
                Ok(Value::int32(
                    i32::try_from(length).map_err(|_| error(code))?,
                ))
            }
            Operator::BytesSubstring | Operator::CodePointSubstring => self.substring(root),
            _ => self.index(root),
        }
    }

    fn substring(&self, root: &Scope<'_>) -> Result<Value> {
        let input = self.operands[0].eval(root, None)?;
        let start = self.operands[1].eval(root, None)?;
        let length = self.operands[2].eval(root, None)?;
        // Both substring operators use classic scalar rendering. Borrow
        // existing BSON strings, including those containing non-UTF-8 bytes.
        let rendered;
        let text = if let Some(bytes) = input
            .as_ref()
            .and_then(Value::scalar)
            .and_then(Bson::as_string_bytes)
        {
            bytes
        } else {
            rendered = string_format::coerce(input.as_ref(), true)?;
            rendered.as_bytes()
        };
        let (start, end) = if self.operator != Operator::CodePointSubstring {
            let start = numeric(start.as_ref(), 16034)?;
            let length = numeric(length.as_ref(), 16035)?;
            let start = coerce_long(start)?;
            let start = usize::try_from(start).map_err(|_| error(50752))?;
            let length = coerce_long(length)?;
            let length = if length < 0 {
                text.len()
            } else {
                length as usize
            };
            let end = start.saturating_add(length).min(text.len());
            if start < text.len() && continuation(text[start]) {
                return Err(error(28656));
            }
            if end < text.len() && continuation(text[end]) {
                return Err(error(28657));
            }
            (start.min(text.len()), end)
        } else {
            let start = integer(Some(numeric(start.as_ref(), 34450)?), 34451)?;
            let length = integer(Some(numeric(length.as_ref(), 34452)?), 34453)?;
            let length = usize::try_from(length).map_err(|_| error(34454))?;
            let start = usize::try_from(start).map_err(|_| error(34455))?;
            let mut start_byte = 0;
            for _ in 0..start {
                if start_byte >= text.len() {
                    return Value::from_bson(Bson::String(String::new()));
                }
                if continuation(text[start_byte]) {
                    return Err(error(34456));
                }
                let length = point_width(text[start_byte]);
                if length > 4 {
                    return Err(error(34457));
                }
                start_byte += length;
            }
            if start_byte > text.len() {
                return Err(error(8));
            }
            let mut end = start_byte;
            for _ in 0..length {
                if end >= text.len() {
                    break;
                }
                if continuation(text[end]) {
                    return Err(error(34458));
                }
                let length = point_width(text[end]);
                if length > 4 {
                    return Err(error(34459));
                }
                end += length;
            }
            (start_byte, end.min(text.len()))
        };
        if end - start >= crate::MAX_BSON_BYTES {
            return Err(error(16493));
        }
        Value::from_bson(Bson::from_string_bytes(text[start..end].to_vec()))
    }

    fn index(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic && self.known_null_result() {
            return Ok(Value::null());
        }
        if !self.classic && self.group_key && known_nonstring(&self.operands[0]) {
            return Err(error(7158007));
        }
        let mut values = Vec::new();
        if !self.classic {
            // Native aggregation binds all arguments before inspecting types.
            // Group keys receive another rewrite that removes unused bounds
            // when a constant invalid needle makes the search unreachable.
            for (index, operand) in self.operands.iter().enumerate() {
                if self.group_key && index >= 2 && known_nonstring(&self.operands[1]) {
                    values.push(None);
                } else {
                    values.push(operand.eval(root, None)?);
                }
            }
        }
        let evaluate = |index: usize| {
            if self.classic {
                self.operands[index].eval(root, None)
            } else {
                Ok(values[index].clone())
            }
        };
        let input = evaluate(0)?;
        let Some(input) = input.filter(|value| !value.is_nullish()) else {
            return Ok(Value::null());
        };
        let code_points = self.operator == Operator::CodePointIndex;
        let text = string(
            Some(&input),
            if !self.classic {
                7158007
            } else if code_points {
                40093
            } else {
                40091
            },
        )?;
        let token = evaluate(1)?;
        let token = string(
            token.as_ref(),
            if self.classic {
                if code_points {
                    40094
                } else {
                    40092
                }
            } else if token.as_ref().is_none_or(Value::is_nullish) {
                7158008
            } else {
                7158009
            },
        )?;
        let bound = |index: usize, default: usize| -> Result<usize> {
            if self.operands.len() <= index {
                return Ok(default);
            }
            let value = evaluate(index)?;
            let code = if self.classic {
                40096
            } else if index == 2 {
                7158003
            } else {
                7158005
            };
            let value = integer(value.as_ref().and_then(Value::scalar), code)?;
            let code = if self.classic {
                40097
            } else if index == 2 {
                7158004
            } else {
                7158006
            };
            usize::try_from(value).map_err(|_| error(code))
        };
        let mut scanned = None;
        let (start, end) = if self.classic {
            let start = bound(2, 0)?;
            // Classic CP execution scans input before evaluating the end bound.
            if code_points {
                scanned = Some(scan_points(text, start, 40095)?);
            }
            (
                start,
                bound(3, scanned.map_or(text.len(), |(count, _)| count))?,
            )
        } else {
            // Native function arguments validate from right to left.
            let end = bound(3, text.len())?;
            (bound(2, 0)?, end)
        };
        let position = if end < start || start > text.len() {
            None
        } else if !code_points {
            let bytes = &text[start..end.min(text.len())];
            string_format::find_bytes(bytes, token).map(|position| position + start)
        } else if text.is_empty() && token.is_empty() {
            Some(0)
        } else {
            let (count, mut byte) = match scanned {
                Some(scanned) => scanned,
                None => scan_points(text, start, 5075307)?,
            };
            (start..end.min(count)).find(|_| {
                let matches = text[byte..].starts_with(token);
                byte += point_width(text[byte]);
                matches
            })
        };
        Ok(Value::int32(
            position.map_or(-1, |position| position as i32),
        ))
    }
}

fn known_null(operand: &Expression) -> bool {
    super::strings::known_null(operand)
}

fn known_nonstring(operand: &Expression) -> bool {
    known_null(operand)
        || matches!(operand, Expression::Constant(value) if value.scalar().and_then(Bson::as_string_bytes).is_none())
        || matches!(operand, Expression::Regex(function) if function.known_default_result())
}

fn string(value: Option<&Value>, code: i32) -> Result<&[u8]> {
    match value
        .and_then(Value::scalar)
        .and_then(Bson::as_string_bytes)
    {
        Some(value) => Ok(value),
        _ => Err(error(code)),
    }
}

fn continuation(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

fn point_width(byte: u8) -> usize {
    (byte.leading_ones() as usize).max(1)
}

fn scan_points(text: &[u8], start: usize, code: i32) -> Result<(usize, usize)> {
    let mut count = 0;
    let mut start_byte = 0;
    let mut position = 0;
    while position < text.len() {
        if continuation(text[position]) {
            return Err(error(code));
        }
        if count == start {
            start_byte = position;
        }
        count += 1;
        position += point_width(text[position]);
    }
    Ok((count, start_byte))
}

fn numeric(value: Option<&Value>, code: i32) -> Result<&Bson> {
    value
        .and_then(Value::scalar)
        .filter(|value| crate::compare::rank(value) == 10)
        .ok_or_else(|| error(code))
}

fn integer(value: Option<&Bson>, code: i32) -> Result<i32> {
    value
        .map(crate::key::numeric_integer)
        .transpose()?
        .flatten()
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| error(code))
}

fn coerce_long(value: &Bson) -> Result<i64> {
    if let Bson::Decimal128(decimal) = value {
        let text = decimal.to_string();
        if text.contains("NaN") || text.contains("Infinity") {
            return Ok(i64::MIN);
        }
        let rounded = crate::key::numeric_i64(value)?.unwrap();
        if rounded == i64::MAX {
            let boundary = Bson::Decimal128("9223372036854775807.5".parse().unwrap());
            if crate::key::compare_numbers(value, &boundary)?.is_ge() {
                return Ok(i64::MIN);
            }
        }
        return Ok(rounded);
    }
    crate::key::numeric_truncated_integer(value)?.ok_or_else(|| error(31109))
}

fn error(code: i32) -> Error {
    let name = match code {
        8 => "UnknownError",
        16020 => "Location16020",
        16034 => "Location16034",
        16035 => "Location16035",
        16493 => "Location16493",
        28656 => "Location28656",
        28657 => "Location28657",
        28667 => "Location28667",
        31109 => "Location31109",
        34450 => "Location34450",
        34451 => "Location34451",
        34452 => "Location34452",
        34453 => "Location34453",
        34454 => "Location34454",
        34455 => "Location34455",
        34456 => "Location34456",
        34457 => "Location34457",
        34458 => "Location34458",
        34459 => "Location34459",
        34470 => "Location34470",
        34471 => "Location34471",
        34472 => "Location34472",
        34473 => "Location34473",
        40091 => "Location40091",
        40092 => "Location40092",
        40093 => "Location40093",
        40094 => "Location40094",
        40095 => "Location40095",
        40096 => "Location40096",
        40097 => "Location40097",
        50752 => "Location50752",
        5075307 => "Location5075307",
        5155800 => "Location5155800",
        5155801 => "Location5155801",
        7158003 => "Location7158003",
        7158004 => "Location7158004",
        7158005 => "Location7158005",
        7158006 => "Location7158006",
        7158007 => "Location7158007",
        7158008 => "Location7158008",
        7158009 => "Location7158009",
        _ => unreachable!("registered string position error"),
    };
    Error::new(
        code,
        name,
        "invalid string position expression argument or result",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substring_alias_uses_byte_positions_and_both_units_coerce_scalars() -> Result<()> {
        // text.legacy_start / text.invalid_start and text.substring_type /
        // text.substring_coercion. The alias shares both UTF-8 byte boundaries.
        use bson::doc;

        let evaluate =
            |name: &str, input: Bson, start: i32, len: i32, constant: bool| -> Result<Bson> {
                let operand = if constant {
                    input.clone()
                } else {
                    Bson::from("$v")
                };
                let expr = Bson::Document(doc! { (name): [operand, start, len] });
                let parsed = Expression::parse(&expr, &Context::default())?.optimize()?;
                let doc = Value::from_document(doc! {"v":input})?;
                Ok(parsed
                    .evaluate(&doc, None)?
                    .unwrap()
                    .scalar()
                    .unwrap()
                    .clone())
            };
        for constant in [false, true] {
            let cut = |op: &str, text: &str, start, len| {
                evaluate(op, Bson::from(text), start, len, constant)
            };
            for op in ["$substr", "$substrBytes"] {
                assert_eq!(cut(op, "parts", -1, 2).unwrap_err().code, 50752);
                assert_eq!(cut(op, "parts", 2, -1)?, Bson::from("rts"));
                assert_eq!(cut(op, "a🚀z", 1, 4)?, Bson::from("🚀"));
                for i in 2..=4 {
                    assert_eq!(cut(op, "a🚀z", i, 0).unwrap_err().code, 28656);
                    assert_eq!(cut(op, "a🚀z", 0, i).unwrap_err().code, 28657);
                }
            }
            assert_eq!(cut("$substrCP", "a🚀z", 1, 1)?, Bson::from("🚀"));
            for op in ["$substrCP", "$substrBytes", "$substr"] {
                assert_eq!(evaluate(op, Bson::Null, 0, 1, constant)?, Bson::from(""));
                assert_eq!(
                    evaluate(op, Bson::Int32(12), 0, 1, constant)?,
                    Bson::from("1")
                );
                assert_eq!(
                    evaluate(op, Bson::Int64(-48627), 1, 3, constant)?,
                    Bson::from("486")
                );
                let date = bson::DateTime::from_millis(4567);
                assert_eq!(
                    evaluate(op, date.into(), 11, 13, constant)?,
                    Bson::from("00:00:04.567Z")
                );
                for bad in [
                    Bson::Boolean(true),
                    Bson::Document(doc! {}),
                    Bson::Array(vec![]),
                ] {
                    assert_eq!(evaluate(op, bad, 0, 1, constant).unwrap_err().code, 16007);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn code_point_bounds_remain_integral_and_nonnegative_after_coercion() -> Result<()> {
        // text.cp_bounds retains distinct start and count errors.
        let row = Value::from_document(bson::doc! {"serial":73155})?;
        for (bound, start_error, count_error) in [
            (Bson::from("3"), 34450, 34452),
            (Bson::Double(1.25), 34451, 34453),
            (Bson::Int32(-2), 34455, 34454),
        ] {
            for (start, count, code) in [
                (bound.clone(), Bson::Int32(2), start_error),
                (Bson::Int32(0), bound, count_error),
            ] {
                let expr = bson::doc! {"$substrCP":["$serial",start,count]};
                let parsed = Expression::parse(&expr.into(), &Context::default())?.optimize()?;
                assert_eq!(parsed.evaluate(&row, None).err().unwrap().code, code);
            }
        }
        Ok(())
    }

    fn decode(hex: &str) -> bson::Document {
        let bytes: Vec<_> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn positions_match_captured_bson_and_unicode_boundaries() {
        for line in crate::test_fixture("string_positions.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let columns: Vec<_> = line.split('\t').collect();
            let root = Value::from_document(decode(columns[0])).unwrap();
            let expression =
                Expression::parse(decode(columns[1]).get("r").unwrap(), &Context::default())
                    .unwrap();
            let result = (|| -> Result<Option<Value>> {
                let mut classic = columns[2] == "aggregate";
                let mut expression = expression.optimize_for_group(&mut classic)?;
                expression.configure_group_execution(classic);
                expression.evaluate(&root, None)
            })();
            if let Some(code) = columns[3].strip_prefix("error:") {
                assert_eq!(
                    result.err().unwrap().code,
                    code.parse::<i32>().unwrap(),
                    "{line}"
                );
            } else {
                let result = result
                    .unwrap()
                    .unwrap()
                    .materialize(crate::MAX_BSON_BYTES)
                    .unwrap();
                assert_eq!(
                    crate::codec::encode(&bson::doc! {"r": result}).unwrap(),
                    crate::codec::encode(&decode(columns[3])).unwrap(),
                    "{line}"
                );
            }
        }
    }
}
