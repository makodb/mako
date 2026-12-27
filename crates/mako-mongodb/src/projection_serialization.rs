//! Inclusion projection serialization and independent find-expression cloning.
use super::{Action, Node, Projection};
use crate::{error::Result, expression::Expression, expression_value::Value};
use bson::Bson;

impl Projection {
    pub(crate) fn explain_pipeline(&self) -> Result<bson::Document> {
        let Bson::Document(mut spec) = self
            .diagnostic_spec()?
            .materialize(crate::expression::MAX_RESULT_BYTES)?
        else {
            unreachable!()
        };
        if !self.pipeline_project() && self.root.child("_id").is_none() {
            spec.remove("_id");
        } else if !self.include && spec.get_bool("_id") == Ok(false) {
            spec.remove("_id");
            let mut reordered = bson::doc! {"_id":false};
            reordered.extend(spec);
            spec = reordered;
        }
        Ok(spec)
    }

    pub fn diagnostic_spec(&self) -> Result<Value> {
        if !self.include {
            // Exclusion projections emit exclusions before computed fields
            // and make the retained identifier explicit at the end.
            let mut children: Vec<_> = self.root.children.iter().collect();
            children.sort_by_key(|(_, node)| !matches!(node.action, Some(Action::Exclude)));
            let mut fields = children
                .into_iter()
                .map(|(name, node)| Ok((name.clone(), node.serialize_for_plan()?)))
                .collect::<Result<Vec<_>>>()?;
            if self.root.child("_id").is_none() {
                fields.push(("_id".into(), Value::from_bson(Bson::Boolean(true))?));
            }
            return Ok(Value::object(fields));
        }
        self.root.serialize_for_plan()
    }

    pub fn validate_serialization(&self, pipeline: bool) -> Result<()> {
        fn visit(node: &Node) -> Result<()> {
            if let Some(Action::Computed(expression)) = &node.action {
                expression.validate_serialization()?;
            }
            for (_, child) in &node.children {
                visit(child)?;
            }
            Ok(())
        }
        if pipeline {
            self.root.serialize_for_plan()?.validate_planned_document()
        } else {
            visit(&self.root)
        }
    }
}

impl Node {
    fn serialize_for_plan(&self) -> Result<Value> {
        match &self.action {
            Some(Action::Computed(expression)) => {
                let value = expression.serialize_for_plan()?;
                // An optimized object expression needs an explicit expression
                // wrapper so its fields cannot be reparsed as projection flags.
                if matches!(expression, Expression::Object { fields, .. } if !fields.is_empty()) {
                    Ok(Value::object(vec![("$expr".into(), value)]))
                } else {
                    Ok(value)
                }
            }
            Some(Action::Include) => Value::from_bson(Bson::Boolean(true)),
            Some(Action::Exclude) => Value::from_bson(Bson::Boolean(false)),
            Some(Action::Slice { .. } | Action::Element(_)) => {
                unreachable!("pipeline projection")
            }
            None => {
                // Included fields precede additions, with a directly included
                // _id first. Nested fields and computed additions retain their
                // original relative order. Explicit _id exclusion is last.
                let mut children: Vec<_> = self.children.iter().collect();
                children.sort_by_key(|(name, node)| match &node.action {
                    Some(Action::Include) if name == "_id" => 0,
                    Some(Action::Include) => 1,
                    Some(Action::Exclude) => 3,
                    _ => 2,
                });
                Ok(Value::object(
                    children
                        .into_iter()
                        .map(|(name, child)| Ok((name.clone(), child.serialize_for_plan()?)))
                        .collect::<Result<_>>()?,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression::Context;

    #[test]
    fn canonical_projections_match_reference_bson() {
        for (index, line) in include_str!("../tests/fixtures/planner_canonical_projection.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let (input, expected) = line.split_once('\t').unwrap();
            let input = decode(input);
            let context = Context::default()
                .bind_let(input.get_document("vars").unwrap())
                .unwrap();
            let mut projection = Projection::parse_pipeline(
                input.get_document("projection").unwrap(),
                false,
                &context,
            )
            .unwrap();
            projection.optimize().unwrap();
            let actual = projection
                .root
                .serialize_for_plan()
                .unwrap()
                .materialize(crate::MAX_BSON_BYTES)
                .unwrap();
            let Bson::Document(actual) = actual else {
                panic!("projection must be an object")
            };
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                crate::codec::encode(decode(expected).get_document("projection").unwrap()).unwrap(),
                "row {index}: {input:?}, actual {actual:?}"
            );
        }
    }

    fn decode(text: &str) -> bson::Document {
        let bytes = text
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        crate::codec::decode(&bytes).unwrap()
    }
}
