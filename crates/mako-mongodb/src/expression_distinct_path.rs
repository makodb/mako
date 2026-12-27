//! Internal expression emitted by the distinct-to-aggregation rewrite.
//! The source projection must retain the whole first component so numeric
//! array subscripts and terminal arrays survive projection.
use super::{field_path, Bson, Context, Error, Expression, Result, Value};
use bson::{FieldName, FieldPath};

#[derive(Clone)]
pub(crate) struct Path {
    pub(super) root: Vec<FieldName>,
    tail: Vec<FieldName>,
}

impl Path {
    pub(super) fn parse(operand: &Bson, context: &Context) -> Result<Expression> {
        let args = match operand {
            Bson::Array(args) => args.as_slice(),
            one => std::slice::from_ref(one),
        };
        let values = args
            .iter()
            .map(|arg| Expression::parse(arg, context))
            .collect::<Result<Vec<_>>>()?;
        let [value] = values.as_slice() else {
            let n = args.len();
            return Err(Error::new(
                16020,
                "Location16020",
                format!("Expression $_internalFindAllValuesAtPath takes exactly 1 arguments. {n} were passed in."),
            ));
        };
        Self::validate(value).map_err(Error::expression_validation)
    }

    fn validate(value: &Expression) -> Result<Expression> {
        let Expression::Constant(value) = value else {
            return Err(Error::new(
                5511201,
                "Location5511201",
                "Expected const expression as argument to _internalFindAllValuesAtPath",
            ));
        };
        let raw = value.materialize(super::MAX_RESULT_BYTES)?;
        let name = raw.as_string_bytes().ok_or_else(|| {
            Error::new(
                9567004,
                "Location9567004",
                "$_internalFindAllValuesAtPath requires argument to be a string",
            )
        })?;
        let mut root = field_path(name)?;
        let tail = root.split_off(1);
        Ok(Expression::DistinctPath(Box::new(Self { root, tail })))
    }

    pub(super) fn serialize(&self) -> FieldName {
        let mut path = self.root.clone();
        path.extend_from_slice(&self.tail);
        path.join_names(".")
    }

    pub(super) fn evaluate(&self, document: &Value) -> Result<Value> {
        let Some(value) = super::extract(document, &self.root) else {
            return Ok(Value::array(Vec::new()));
        };
        let input = value.materialize(super::MAX_RESULT_BYTES)?;
        let values = crate::distinct::values_at_path(&input, &self.tail)?;
        Value::from_bson(Bson::Array(values))
    }
}
