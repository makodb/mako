//! Per-evaluation lexical bindings. Expressions and cursors never own mutable
//! variable values, so evaluating a clone cannot change another execution.
use super::Expression;
use crate::{error::Result, expression_value::Value};
use std::collections::{HashMap, HashSet};

pub(super) enum Binding<'a> {
    Value(Option<Value>),
    Deferred(&'a Expression, &'a Scope<'a>),
}

pub(super) struct Frame<'a> {
    pub values: HashMap<usize, Binding<'a>>,
    pub constants: &'a HashSet<usize>,
    pub parent: Option<&'a Frame<'a>>,
}

pub(crate) struct Scope<'a> {
    pub(super) root: &'a Value,
    pub(super) frame: Option<&'a Frame<'a>>,
}

impl<'a> Scope<'a> {
    pub fn new(root: &'a Value) -> Self {
        Self { root, frame: None }
    }

    pub fn is_constant(&self, id: usize) -> bool {
        let mut frame = self.frame;
        while let Some(current) = frame {
            if current.values.contains_key(&id) {
                return current.constants.contains(&id);
            }
            frame = current.parent;
        }
        false
    }

    pub fn variable(&self, id: usize) -> Result<Option<Value>> {
        let mut frame = self.frame;
        while let Some(current) = frame {
            if let Some(binding) = current.values.get(&id) {
                return match binding {
                    Binding::Value(value) => Ok(value.clone()),
                    Binding::Deferred(expression, outer) => expression.eval(outer, None),
                };
            }
            frame = current.parent;
        }
        unreachable!("local references are resolved while parsing")
    }
}
