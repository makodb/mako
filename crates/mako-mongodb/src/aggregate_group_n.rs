//! Group-key binding and executor-specific N initializer evaluation.
use super::super::error;
use crate::n_accumulator::validate;
pub(super) use crate::n_accumulator::{parse, Values};
use crate::{
    error::Result,
    expression::Expression,
    expression_value::{Data, Value},
};

pub(super) fn initialize(
    expression: &Expression,
    key: &Value,
    classic: bool,
    named_key: bool,
) -> Result<usize> {
    let constant = expression.is_constant();
    let empty = Value::object(Vec::new());
    let root = if classic && !matches!(key.data(), Data::Object { .. }) {
        &empty
    } else {
        key
    };
    let mut bound;
    let expression = if !classic && !named_key {
        bound = expression.clone();
        bound.bind_empty_group_root();
        &bound
    } else {
        expression
    };
    let (value, conversion_failure) = if classic {
        (expression.evaluate(root, None)?, false)
    } else {
        expression.evaluate_group_initializer(root)?
    };
    if !classic && !constant && conversion_failure {
        return Err(error(
            7695201,
            "N accumulator initializer did not produce its state",
        ));
    }
    validate(value.as_ref(), classic, constant)
}
