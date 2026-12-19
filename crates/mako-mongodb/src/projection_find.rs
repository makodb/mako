//! Evaluate find projections before BSON serialization so later expression
//! errors precede output size errors. Trials retain these shared values until emit.
use super::*;
use crate::expression_value::Data;

#[derive(Clone, Copy)]
struct Mode<'a> {
    include: bool,
    slice_allowed: bool,
    positional: Option<Selection<'a>>,
}

impl Projection {
    pub fn apply_shared(&self, document: Document, query: &Query) -> Result<Value> {
        let score = self.score(&document, query)?;
        self.project(document, query, score)
    }

    pub(super) fn score(&self, document: &Document, query: &Query) -> Result<Option<f64>> {
        if !self.root.children.is_empty() && query.text().is_some() {
            query.text_score(document)
        } else {
            Ok(None)
        }
    }

    pub(super) fn project(
        &self,
        document: Document,
        query: &Query,
        score: Option<f64>,
    ) -> Result<Value> {
        let positional = self
            .positional
            .as_ref()
            .map(|path| -> Result<_> {
                Ok(Selection {
                    path,
                    index: query.position(&document)?,
                })
            })
            .transpose()?;
        if self.root.children.is_empty() {
            // An empty inclusion is the key projection of a collection scan.
            return Value::from_document(if self.include {
                Document::new()
            } else {
                document
            });
        }
        let root = if query.text().is_some() {
            Value::from_document(document)?.with_text_score(score)
        } else if let Some((path, near)) = query.near() {
            let metadata = near
                .closest(&document, path)?
                .map(|hit| Ok::<_, Error>((hit.distance, Value::from_bson(hit.location.clone())?)))
                .transpose()?;
            let row = Value::from_document(document)?;
            match metadata {
                Some((distance, point)) => row.with_proximity(distance, point),
                None => row,
            }
        } else {
            Value::from_document(document)?
        };
        self.root.find_document(
            Some(&root),
            &root,
            Mode {
                include: self.include,
                slice_allowed: true,
                positional,
            },
        )
    }
}

impl Node {
    fn find_document(&self, input: Option<&Value>, root: &Value, mode: Mode<'_>) -> Result<Value> {
        let fields = input.and_then(Value::fields).unwrap_or(&[]);
        let mut output = Vec::new();
        for (name, value) in fields {
            let positional = mode
                .positional
                .filter(|selection| selection.path.first() == Some(name))
                .map(|selection| Selection {
                    path: &selection.path[1..],
                    ..selection
                });
            let selected = match self.child(name) {
                Some(node) if !mode.include || node.has_ordinary() => {
                    node.find_value(Some(value), root, Mode { positional, ..mode })?
                }
                None if !mode.include => Some(value.clone()),
                _ => None,
            };
            if let Some(value) = selected {
                output.push((name.clone(), value));
            }
        }
        for (name, node) in &self.children {
            if (node.has_computed() && !output.iter().any(|(key, _)| key == name))
                || (mode.include && matches!(node.action, Some(Action::Element(_))))
            {
                let value = input.and_then(|input| input.get(name));
                if let Some(value) = node.find_value(
                    value,
                    root,
                    Mode {
                        positional: None,
                        ..mode
                    },
                )? {
                    output.push((name.clone(), value));
                }
            }
        }
        Ok(Value::object(output))
    }

    fn find_value(
        &self,
        value: Option<&Value>,
        root: &Value,
        mode: Mode<'_>,
    ) -> Result<Option<Value>> {
        if let Some(selection) = mode
            .positional
            .filter(|_| matches!(value.map(Value::data), Some(Data::Array(_))))
        {
            let projected = self.find_value(
                value,
                root,
                Mode {
                    positional: None,
                    ..mode
                },
            )?;
            if let Some(Data::Array(values)) = projected.as_ref().map(Value::data) {
                let index = selection.index.ok_or_else(|| {
                    projection_error!(
                        51246,
                        "positional operator '.$' couldn't find a matching element in the array"
                    )
                })?;
                let value = values.get(index).ok_or_else(|| {
                    projection_error!(51247, "positional projection array element is out of range")
                })?;
                return Ok(Some(Value::array(vec![value.clone()])));
            }
            return Ok(projected);
        }
        match &self.action {
            Some(Action::Include) => Ok(value.cloned()),
            Some(Action::Exclude) => Ok(None),
            Some(Action::Slice { skip, limit }) => match value.map(Value::data) {
                Some(Data::Array(values)) if mode.slice_allowed => {
                    Ok(Some(Value::array(slice(values, *skip, *limit))))
                }
                _ => Ok(value.cloned()),
            },
            Some(Action::Computed(expression)) => expression.evaluate(root, None),
            Some(Action::Element(matcher)) => match value.map(Value::data) {
                Some(Data::Array(values)) => Ok(matcher
                    .first(values)?
                    .map(|value| Value::array(vec![value.clone()]))),
                _ => Ok(None),
            },
            None => match value.map(Value::data) {
                Some(Data::Object { .. }) => self.find_document(value, root, mode).map(Some),
                Some(Data::Array(values)) => {
                    let mut output = Vec::new();
                    for value in values {
                        let child_mode = Mode {
                            slice_allowed: mode.slice_allowed
                                && !matches!(value.data(), Data::Array(_)),
                            positional: None,
                            ..mode
                        };
                        if let Some(value) = self.find_value(Some(value), root, child_mode)? {
                            output.push(value);
                        }
                    }
                    Ok(Some(Value::array(output)))
                }
                _ if self.has_computed() => self.find_document(None, root, mode).map(Some),
                _ if !mode.include => Ok(value.cloned()),
                _ => Ok(None),
            },
        }
    }
}
