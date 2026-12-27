//! Evaluate a $redact rule once per visited document, keeping the original
//! root while rebinding CURRENT. Arrays carry the rule through to their members.
use super::{
    scope::{Binding, Frame},
    Bson, Context, Data, Error, Expression, Result, Scope, Value,
};
use bson::FieldName;
use std::collections::{HashMap, HashSet};

pub(crate) struct Redact {
    current: usize,
    expression: Expression,
}

enum Parent<'a> {
    Object {
        rest: &'a [(FieldName, Value)],
        output: Vec<(FieldName, Value)>,
    },
    Array {
        rest: &'a [Value],
        output: Vec<Value>,
    },
}

impl Redact {
    pub(crate) fn parse(operand: &Bson, context: &Context) -> Result<Self> {
        let mut context = context.clone();
        let current = context.define_local("CURRENT")?;
        for (name, value) in [("KEEP", "keep"), ("DESCEND", "descend"), ("PRUNE", "prune")] {
            context.bind_lookup(
                &name.into(),
                Some(Value::from_bson(Bson::String(value.into()))?),
            );
        }
        Ok(Self {
            current,
            expression: Expression::parse(operand, &context)?,
        })
    }

    pub(crate) fn optimize(&mut self) -> Result<()> {
        self.expression = std::mem::replace(&mut self.expression, Expression::Remove).optimize()?;
        Ok(())
    }

    pub(crate) fn uses_random(&mut self) -> bool {
        self.expression.uses_random()
    }

    pub(crate) fn describe(&self) -> Result<Bson> {
        self.expression
            .serialize_for_plan()?
            .materialize(super::MAX_RESULT_BYTES)
    }

    pub(crate) fn apply(&self, root: &Value) -> Result<Option<Value>> {
        let constants = HashSet::new();
        let mut frame = Frame {
            values: HashMap::new(),
            constants: &constants,
            parent: None,
        };
        // Use a stack of slices so visiting a wide array needs only one
        // continuation and deeply nested computed values do not recurse.
        let mut parents = Vec::new();
        let mut current = root;
        'visit: loop {
            crate::session_cache::check_interrupt()?;
            let mut result = match current.data() {
                Data::Object { fields, .. } => {
                    frame
                        .values
                        .insert(self.current, Binding::Value(Some(current.clone())));
                    let action = self.expression.eval(
                        &Scope {
                            root,
                            frame: Some(&frame),
                        },
                        None,
                    )?;
                    match action.as_ref().map(Value::data) {
                        Some(Data::Scalar(Bson::String(s))) if s == "prune" => None,
                        Some(Data::Scalar(Bson::String(s))) if s == "keep" => Some(current.clone()),
                        Some(Data::Scalar(Bson::String(s))) if s == "descend" => {
                            if let Some((_, first)) = fields.first() {
                                parents.push(Parent::Object {
                                    rest: fields,
                                    output: Vec::new(),
                                });
                                current = first;
                                continue;
                            }
                            Some(current.clone())
                        }
                        _ => return Err(invalid_action(action.as_ref())?),
                    }
                }
                Data::Array(values) if !values.is_empty() => {
                    parents.push(Parent::Array {
                        rest: values,
                        output: Vec::new(),
                    });
                    current = &values[0];
                    continue;
                }
                _ => Some(current.clone()),
            };
            while let Some(parent) = parents.pop() {
                result = match parent {
                    Parent::Object { rest, mut output } => {
                        let ((name, _), rest) = rest.split_first().unwrap();
                        if let Some(value) = result {
                            output.push((name.clone(), value));
                        }
                        if let Some((_, next)) = rest.first() {
                            parents.push(Parent::Object { rest, output });
                            current = next;
                            continue 'visit;
                        }
                        Some(Value::object(output))
                    }
                    Parent::Array { rest, mut output } => {
                        let rest = &rest[1..];
                        if let Some(value) = result {
                            output.push(value);
                        }
                        if let Some(next) = rest.first() {
                            parents.push(Parent::Array { rest, output });
                            current = next;
                            continue 'visit;
                        }
                        Some(Value::array(output))
                    }
                };
            }
            return Ok(result);
        }
    }
}

fn invalid_action(action: Option<&Value>) -> Result<Error> {
    let mut message = b"$redact's expression should not return anything aside from the variables $$KEEP, $$DESCEND, and $$PRUNE, but returned ".to_vec();
    if let Some(value) = action {
        crate::bson_diagnostic::shared(&mut message, value, true)?;
    } else {
        message.extend_from_slice(b"MISSING");
    }
    Ok(Error::from_bytes(17053, "Location17053", message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_traverses_computed_arrays_without_recursive_calls() {
        let mut nested = Value::object(vec![(
            "remove".into(),
            Value::from_bson(Bson::Boolean(true)).unwrap(),
        )]);
        for _ in 0..2048 {
            nested = Value::array(vec![nested]);
        }
        let root = Value::object(vec![("v".into(), nested)]);
        let rule = Redact::parse(
            &Bson::Document(bson::doc! {
                "$cond":["$remove", "$$PRUNE", "$$DESCEND"]
            }),
            &Context::default(),
        )
        .unwrap();
        let result = rule.apply(&root).unwrap().unwrap();
        assert_eq!(result.depth(), root.depth() - 1);
        let keep = Redact::parse(&Bson::String("$$KEEP".into()), &Context::default()).unwrap();
        assert_eq!(
            keep.apply(&root).unwrap().unwrap().identity(),
            root.identity()
        );
    }
}
