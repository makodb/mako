//! Native binding use counts follow constant branch selection and nested scopes.
use super::{inline_alias, Function};
use crate::expression::{context, control, Expression};
use crate::expression_value::Value;
use std::collections::HashMap;

type Constants = HashMap<usize, Option<Value>>;

impl Function {
    fn constants(&self, outer: &Constants) -> Constants {
        let mut constants = outer.clone();
        for (id, expression) in &self.bindings {
            if let Some(value) = expression.static_native_value(outer) {
                constants.insert(*id, value);
            }
        }
        constants
    }

    fn configure_native(&mut self, outer: &Constants) {
        if self.classic {
            return;
        }
        for (_, expression) in &mut self.bindings {
            expression.configure_native_bindings(outer);
        }
        let constants = self.constants(outer);
        self.body.configure_native_bindings(&constants);
        self.constant_ids = self
            .bindings
            .iter()
            .filter_map(|(id, _)| constants.contains_key(id).then_some(*id))
            .collect();
        self.uses = self.body.native_references(&constants, self.group_key);
        self.native_constant = self.body.static_native_value(&constants);
    }

    fn free_native_references(&self, outer: &Constants) -> HashMap<usize, usize> {
        let constants = self.constants(outer);
        let mut result = self.body.native_references(&constants, self.group_key);
        for (id, value) in &self.bindings {
            let count = result.remove(id).unwrap_or(0);
            if count == 0 {
                continue;
            }
            let multiplier = if inline_alias(value) { count } else { 1 };
            for (id, count) in value.native_references(outer, self.group_key) {
                let entry = result.entry(id).or_default();
                *entry = entry.saturating_add(count.saturating_mul(multiplier));
            }
        }
        result
    }
}

impl Expression {
    pub(in crate::expression) fn configure_native_bindings(&mut self, constants: &Constants) {
        self.visit_if(&mut |expression| {
            if let Self::Let(function) = expression {
                function.configure_native(constants);
                return false;
            }
            true
        });
    }

    fn static_native_value(&self, constants: &Constants) -> Option<Option<Value>> {
        let mut expression = self.clone();
        expression.visit_if(&mut |expression| {
            let known = match expression {
                Self::Variable(id, path) => constants
                    .get(id)
                    .map(|value| context::variable_path(value.as_ref(), path)),
                Self::Let(function) => function.native_constant.clone(),
                _ => None,
            };
            if let Some(value) = known {
                *expression = value.map(Self::Constant).unwrap_or(Self::Remove);
                return false;
            }
            true
        });
        expression
            .is_constant()
            .then(|| expression.evaluate(&Value::object(Vec::new()), None).ok())
            .flatten()
    }

    fn static_native_truth(&self, constants: &Constants) -> Option<bool> {
        if let Self::Control(control::Control::Not(operand)) = self {
            return operand.static_native_truth(constants).map(|value| !value);
        }
        // Native coercion of a missing constant retains its fill-empty node.
        // That node prevents branch pruning even though runtime truth is false.
        self.static_native_value(constants)?
            .and_then(|value| control::truthy(Some(&value)).ok())
    }

    pub(super) fn native_references(
        &self,
        constants: &Constants,
        group_key: bool,
    ) -> HashMap<usize, usize> {
        let mut references: HashMap<usize, usize> = HashMap::new();
        self.clone().visit_if(&mut |expression| {
            match expression {
                Self::Control(control::Control::Cond(parts)) => {
                    if let Some(truthy) = parts[0].static_native_truth(constants) {
                        *expression = parts[if truthy { 1 } else { 2 }].clone();
                        for (id, count) in expression.native_references(constants, group_key) {
                            let entry = references.entry(id).or_default();
                            *entry = entry.saturating_add(count);
                        }
                        return false;
                    }
                }
                Self::Control(control::Control::Switch {
                    branches, default, ..
                }) => {
                    let mut retained = Vec::new();
                    for (condition, body) in std::mem::take(branches) {
                        match condition.static_native_truth(constants) {
                            Some(false) => (),
                            Some(true) => {
                                *default = Some(Box::new(body));
                                break;
                            }
                            None => retained.push((condition, body)),
                        }
                    }
                    *branches = retained;
                }
                Self::Control(control::Control::Boolean {
                    conjunction,
                    operands,
                    ..
                }) if group_key => {
                    // Group-key projection receives another native rewrite
                    // pass after boolean folding. Accumulator inputs retain
                    // bindings that became unused during the final pass.
                    if let Some(index) = operands.iter().position(|operand| {
                        operand
                            .static_native_truth(constants)
                            .is_some_and(|truth| truth != *conjunction)
                    }) {
                        operands.truncate(index + 1);
                    }
                }
                Self::Control(control::Control::IfNull(operands)) => {
                    if let Some(index) = operands.iter().position(|operand| {
                        operand
                            .static_native_value(constants)
                            .is_some_and(|v| v.is_some_and(|v| !v.is_nullish()))
                    }) {
                        operands.truncate(index + 1);
                    }
                }
                Self::Variable(id, _) => {
                    let count = references.entry(*id).or_default();
                    *count = count.saturating_add(1);
                }
                Self::Let(function) => {
                    for (id, count) in function.free_native_references(constants) {
                        let entry = references.entry(id).or_default();
                        *entry = entry.saturating_add(count);
                    }
                    return false;
                }
                _ => (),
            }
            true
        });
        references
    }
}
