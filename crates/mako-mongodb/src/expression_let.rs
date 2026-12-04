//! Lexically scoped expression variables and execution-specific binding reuse.
use super::{
    scope::{Binding, Frame},
    Context, Expression, Scope,
};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;
use std::collections::{HashMap, HashSet};

#[path = "expression_let_native.rs"]
mod native;

#[derive(Clone)]
pub(crate) struct Function {
    pub bindings: Vec<(usize, Expression)>,
    pub binding_names: HashMap<usize, bson::FieldName>,
    pub body: Box<Expression>,
    pub classic: bool,
    pub group_key: bool,
    uses: HashMap<usize, usize>,
    constant_ids: HashSet<usize>,
    native_constant: Option<Option<Value>>,
}

impl Function {
    pub fn parse(operand: &Bson, context: &Context) -> Result<Self> {
        let Bson::Document(document) = operand else {
            return Err(error(16874, "$let requires an object"));
        };
        let (mut variables, mut body) = (None, None);
        for (name, value) in document {
            match name.as_str() {
                Some("vars") => variables = Some(value),
                Some("in") => body = Some(value),
                _ => return Err(error(16875, "unknown $let argument")),
            }
        }
        let variables = variables.ok_or_else(|| error(16876, "$let requires vars"))?;
        let body = body.ok_or_else(|| error(16877, "$let requires in"))?;
        let variables: Vec<_> = match variables {
            Bson::Document(variables) => variables.iter().map(|(n, v)| (n.clone(), v)).collect(),
            Bson::Array(variables) => variables
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string().into(), v))
                .collect(),
            _ => return Err(error(10065, "$let vars must be an object")),
        };
        // Parse every initializer in the outer scope before validating names.
        let children = variables
            .iter()
            .map(|(_, v)| Expression::parse(v, context))
            .collect::<Result<Vec<_>>>()?;
        let mut inner = context.clone();
        let mut bindings = Vec::with_capacity(children.len());
        let mut binding_names = HashMap::new();
        for ((name, _), value) in variables.into_iter().zip(children) {
            let id = inner.define_local(&name)?;
            binding_names.insert(id, name);
            bindings.push((id, value));
        }
        let body = Box::new(Expression::parse(body, &inner)?);
        let uses = body.native_references(&HashMap::new(), false);
        Ok(Self {
            bindings,
            binding_names,
            body,
            classic: true,
            group_key: false,
            uses,
            constant_ids: HashSet::new(),
            native_constant: None,
        })
    }

    pub fn parsed_classic_group(&self) -> bool {
        self.bindings
            .iter()
            .any(|(_, value)| value.parsed_classic_group())
            || self.body.parsed_classic_group()
    }

    pub fn optimize(mut self: Box<Self>, classic: &mut bool) -> Result<Expression> {
        if self.bindings.is_empty() {
            return self.body.optimize_tracking(classic);
        }
        self.bindings = self
            .bindings
            .into_iter()
            .map(|(id, value)| Ok((id, value.optimize_tracking(classic)?)))
            .collect::<Result<_>>()?;
        self.body = Box::new(self.body.optimize_tracking(classic)?);
        self.uses = self.body.native_references(&HashMap::new(), self.group_key);
        Ok(Expression::Let(self))
    }

    pub fn evaluate(&self, outer: &Scope<'_>) -> Result<Option<Value>> {
        self.with_frame(outer, |inner| self.body.eval(inner, None))
    }

    pub(super) fn evaluate_initializer(&self, outer: &Scope<'_>) -> Result<(Option<Value>, bool)> {
        self.with_frame(outer, |inner| {
            if inner
                .frame
                .unwrap()
                .values
                .values()
                .any(|binding| matches!(binding, Binding::Value(_)))
            {
                // A retained runtime binding keeps numeric conversion outside
                // the body. Inlined bindings expose individual branch types.
                self.body
                    .eval(inner, None)
                    .map(|value| (value, self.body.known_nonnumeric()))
            } else {
                self.body
                    .group_initializer_value(inner, super::initializer::Position::LetBody)
            }
        })
    }

    pub(super) fn constant_result(&self) -> Option<Option<Value>> {
        self.native_constant.clone()
    }

    fn with_frame<T>(
        &self,
        outer: &Scope<'_>,
        execute: impl FnOnce(&Scope<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut frame = Frame {
            values: HashMap::new(),
            constants: &self.constant_ids,
            parent: outer.frame,
        };
        // The newer executor nests bindings in reverse order and inlines a
        // binding with one reference. Constant and variable aliases also inline.
        for index in 0..self.bindings.len() {
            let index = if self.classic {
                index
            } else {
                self.bindings.len() - 1 - index
            };
            let (id, expression) = &self.bindings[index];
            let count = self.uses.get(id).copied().unwrap_or(0);
            if !self.classic && count == 0 && !self.constant_ids.contains(id) {
                continue;
            }
            let value = if !self.classic
                && (count == 1 || inline_alias(expression) || self.constant_ids.contains(id))
            {
                Binding::Deferred(expression, outer)
            } else {
                Binding::Value(expression.eval(outer, None)?)
            };
            frame.values.insert(*id, value);
        }
        execute(&Scope {
            root: outer.root,
            frame: Some(&frame),
        })
    }
}

fn inline_alias(expression: &Expression) -> bool {
    matches!(expression, Expression::Constant(_) | Expression::Remove)
        || matches!(expression, Expression::Variable(_, path) if path.is_empty())
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        16874 => "Location16874",
        16875 => "Location16875",
        16876 => "Location16876",
        16877 => "Location16877",
        10065 => "Location10065",
        _ => unreachable!(),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn concurrent_evaluations_share_expressions_without_sharing_bindings() {
        let expression = Expression::parse(
            &Bson::Document(doc! {"$let": {
                "vars": {"x": "$n"}, "in": ["$$x", {"$let": {
                    "vars": {"x": {"$add": ["$$x", 1]}, "y": "$$x"},
                    "in": ["$$x", "$$y"]
                }}, "$$x"]
            }}),
            &Context::default(),
        )
        .unwrap()
        .optimize()
        .unwrap();
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let expression = &expression;
                scope.spawn(move || {
                    for item in 0..50 {
                        let n = worker * 100 + item;
                        let root = Value::from_document(doc! {"n": n}).unwrap();
                        assert_eq!(
                            expression
                                .evaluate(&root, None)
                                .unwrap()
                                .unwrap()
                                .materialize(1024)
                                .unwrap(),
                            Bson::Array(vec![
                                n.into(),
                                Bson::Array(vec![(n + 1).into(), n.into()]),
                                n.into()
                            ])
                        );
                    }
                });
            }
        });
        let mut native = expression.clone();
        native.configure_group_execution(false);
        let root = Value::from_document(doc! {"n": 17}).unwrap();
        assert_eq!(
            native
                .evaluate(&root, None)
                .unwrap()
                .unwrap()
                .materialize(1024)
                .unwrap(),
            expression
                .evaluate(&root, None)
                .unwrap()
                .unwrap()
                .materialize(1024)
                .unwrap()
        );
    }

    fn decode(text: &str) -> bson::Document {
        let bytes = text
            .as_bytes()
            .chunks_exact(2)
            .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn local_binding_caches_and_storage_match_reference_memory() {
        let mut differences = Vec::new();
        for (index, line) in include_str!("../tests/fixtures/let_expression_memory.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let root = Value::from_document(decode(parts[0])).unwrap();
            root.enable_cursor_cache();
            let expression =
                Expression::parse(decode(parts[1]).get("v").unwrap(), &Context::default())
                    .unwrap()
                    .optimize()
                    .unwrap();
            let value = expression.evaluate(&root, None).unwrap();
            let mut actual = bson::Document::new();
            if let Some(value) = &value {
                actual.insert("r", value.materialize(crate::MAX_BSON_BYTES).unwrap());
            }
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                crate::codec::encode(&decode(parts[3])).unwrap(),
                "row {index}"
            );
            let value = value.unwrap_or_else(Value::null);
            let expected = parts[2].parse::<usize>().unwrap();
            for output in [
                value.clone(),
                value.owned(),
                crate::expression_value::storage::decode(
                    &crate::expression_value::storage::serialize(&value).unwrap(),
                )
                .unwrap(),
            ] {
                let actual = output.expression_memory(true);
                if actual != expected {
                    differences.push((index, actual, expected));
                }
            }
        }
        assert!(
            differences.is_empty(),
            "{} allocation differences; first {:?}",
            differences.len(),
            &differences[..differences.len().min(8)]
        );
    }
}
