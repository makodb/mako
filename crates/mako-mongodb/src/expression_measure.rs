//! BSON byte sizes and unsigned timestamp components.
use super::Scope;
use super::{Context, Expression, MAX_RESULT_BYTES};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::{spec::BinarySubtype, Bson};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    BinarySize,
    BsonSize,
    TimestampSecond,
    TimestampIncrement,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub operand: Box<Expression>,
    pub classic: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::BinarySize => "$binarySize",
            Operator::BsonSize => "$bsonSize",
            Operator::TimestampSecond => "$tsSecond",
            Operator::TimestampIncrement => "$tsIncrement",
        }
    }

    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let [operand]: [Expression; 1] = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| {
                Error::new(
                    16020,
                    "Location16020",
                    "size and timestamp expressions require one argument",
                )
            })?;
        Ok(Self {
            operator: match operator {
                "$binarySize" => Operator::BinarySize,
                "$bsonSize" => Operator::BsonSize,
                "$tsSecond" => Operator::TimestampSecond,
                "$tsIncrement" => Operator::TimestampIncrement,
                _ => unreachable!("size and timestamp operators are dispatched explicitly"),
            },
            operand: Box::new(operand),
            classic: true,
        })
    }

    pub fn requires_classic(&self) -> bool {
        self.operator == Operator::BinarySize
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operand = Box::new(self.operand.optimize_tracking(classic)?);
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let Some(value) = self
            .operand
            .eval(root, None)?
            .filter(|value| !value.is_nullish())
        else {
            return Ok(Value::null());
        };
        let result = match self.operator {
            Operator::BinarySize => {
                let length = match value.scalar() {
                    Some(Bson::String(value)) => value.len(),
                    Some(Bson::RawString(value)) => value.len(),
                    Some(Bson::RawLegacy(value))
                        if matches!(value.as_ref(), bson::RawLegacy::BinaryOld(_)) =>
                    {
                        let bson::RawLegacy::BinaryOld(bytes) = value.as_ref() else {
                            unreachable!()
                        };
                        bytes.len()
                    }
                    // The reference exposes the old binary subtype's embedded
                    // four-byte length as part of its binary content.
                    Some(Bson::Binary(value)) => {
                        value.bytes.len()
                            + usize::from(value.subtype == BinarySubtype::BinaryOld) * 4
                    }
                    _ => {
                        return Err(Error::new(
                            51276,
                            "Location51276",
                            format!(
                                "$binarySize requires a string or BinData argument, found: {}",
                                super::inspection::type_name(Some(&value))
                            ),
                        ))
                    }
                };
                Bson::Int32(
                    i32::try_from(length)
                        .map_err(|_| error(34470, "binary size exceeds the integer range"))?,
                )
            }
            Operator::BsonSize => {
                if !matches!(value.data(), Data::Object { .. }) {
                    return Err(error(
                        if self.classic { 31393 } else { 7158301 },
                        "$bsonSize requires a document",
                    ));
                }
                if self.classic && value.serialization_depth() > 200 {
                    return Err(Error::new(
                        15,
                        "Overflow",
                        "BSON size input exceeds the nesting limit",
                    ));
                }
                if value.bytes() > 125 * 1024 * 1024 {
                    return Err(error(13548, "BSON size input exceeds the buffer limit"));
                }
                value.check_size(Some(MAX_RESULT_BYTES))?;
                Bson::Int32(value.bytes() as i32)
            }
            Operator::TimestampSecond | Operator::TimestampIncrement => {
                let Some(Bson::Timestamp(value)) = value.scalar() else {
                    let code = match (self.operator, self.classic) {
                        (Operator::TimestampSecond, true) => 5687301,
                        (Operator::TimestampIncrement, true) => 5687302,
                        (Operator::TimestampSecond, false) => 7157900,
                        (Operator::TimestampIncrement, false) => 7157901,
                        _ => unreachable!(),
                    };
                    return Err(error(code, "timestamp expression requires a timestamp"));
                };
                Bson::Int64(i64::from(if self.operator == Operator::TimestampSecond {
                    value.time
                } else {
                    value.increment
                }))
            }
        };
        Value::from_bson(result)
    }
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        13548 => "Location13548",
        31393 => "Location31393",
        34470 => "Location34470",
        51276 => "Location51276",
        5687301 => "Location5687301",
        5687302 => "Location5687302",
        7157900 => "Location7157900",
        7157901 => "Location7157901",
        7158301 => "Location7158301",
        _ => unreachable!(),
    };
    Error::new(code, name, message)
}
