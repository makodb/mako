//! Type inspection preserves missing and deprecated BSON types without
//! materializing shared intermediate containers.
use super::{Context, Expression};
use crate::error::{Error, Result};
use crate::expression_value::{Data, Value};
use bson::Bson;

#[derive(Clone)]
pub(crate) enum Operator {
    Type,
    IsNumber,
    IsArray,
}

pub(super) fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Expression> {
    let values = match operand {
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
                "type expression requires one argument",
            )
        })?;
    let operator = match operator {
        "$type" => Operator::Type,
        "$isNumber" => Operator::IsNumber,
        "$isArray" => Operator::IsArray,
        _ => unreachable!("type operators are dispatched explicitly"),
    };
    Ok(Expression::Inspect(operator, Box::new(operand)))
}

impl Operator {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Type => "$type",
            Self::IsNumber => "$isNumber",
            Self::IsArray => "$isArray",
        }
    }

    pub fn evaluate(&self, value: Option<&Value>) -> Result<Value> {
        Value::from_bson(match self {
            Self::Type => Bson::String(type_name(value).into()),
            Self::IsArray => Bson::Boolean(matches!(value.map(Value::data), Some(Data::Array(_)))),
            Self::IsNumber => Bson::Boolean(matches!(
                value.and_then(Value::scalar),
                Some(Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_))
            )),
        })
    }
}

pub(super) fn type_name(value: Option<&Value>) -> &'static str {
    match value.map(Value::data) {
        None | Some(Data::Missing) => "missing",
        Some(Data::Array(_)) => "array",
        Some(Data::Object { .. }) => "object",
        Some(Data::Scalar(value)) => match value {
            Bson::Double(_) => "double",
            Bson::String(_) | Bson::RawString(_) => "string",
            Bson::Binary(_) => "binData",
            Bson::Undefined => "undefined",
            Bson::ObjectId(_) => "objectId",
            Bson::Boolean(_) => "bool",
            Bson::DateTime(_) => "date",
            Bson::Null => "null",
            Bson::RegularExpression(_) => "regex",
            Bson::DbPointer(_) => "dbPointer",
            Bson::JavaScriptCode(_) => "javascript",
            Bson::Symbol(_) => "symbol",
            Bson::JavaScriptCodeWithScope(_) => "javascriptWithScope",
            Bson::Int32(_) => "int",
            Bson::Timestamp(_) => "timestamp",
            Bson::Int64(_) => "long",
            Bson::Decimal128(_) => "decimal",
            Bson::MinKey => "minKey",
            Bson::MaxKey => "maxKey",
            Bson::Array(_) | Bson::Document(_) => unreachable!("containers have shared values"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_inspection_does_not_materialize_unbounded_shared_containers() {
        let mut object = Value::from_bson(Bson::Int32(1)).unwrap();
        for _ in 0..80 {
            object = Value::object(vec![("a".into(), object.clone()), ("b".into(), object)]);
        }
        assert_eq!(object.bytes(), usize::MAX);
        let array = Value::array(vec![object.clone(), object.clone()]);
        for (value, name, is_array) in [(&object, "object", false), (&array, "array", true)] {
            assert_eq!(
                Operator::Type.evaluate(Some(value)).unwrap().scalar(),
                Some(&Bson::String(name.into()))
            );
            assert_eq!(
                Operator::IsArray.evaluate(Some(value)).unwrap().scalar(),
                Some(&Bson::Boolean(is_array))
            );
            assert_eq!(
                Operator::IsNumber.evaluate(Some(value)).unwrap().scalar(),
                Some(&Bson::Boolean(false))
            );
        }
    }
}
