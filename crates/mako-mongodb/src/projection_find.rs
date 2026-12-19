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

#[derive(Clone, Copy)]
enum IdentifierKey {
    Stored,
    Comparison,
}

#[derive(Clone, Default)]
pub(super) struct Metadata {
    record_id: bool,
    clustered: bool,
    index_key: bool,
    identifier: Option<IdentifierKey>,
    sort: Option<std::sync::Arc<crate::sort::Sort>>,
    pub(super) only_keys: bool,
}

impl Projection {
    pub(crate) fn prepare_metadata(&mut self, sort: Option<&crate::sort::Sort>) -> Result<()> {
        if self.root.has_computed() {
            let mut deps = crate::expression::Dependencies::default();
            self.dependencies(&mut deps);
            self.metadata.record_id = deps.record_id;
            self.metadata.index_key = deps.index_key;
            if deps.sort_key {
                let pattern = sort
                    .filter(|sort| sort.natural_reverse.is_none())
                    .ok_or_else(|| {
                        Error::bad_value("cannot use sortKey $meta projection without a sort")
                    })?;
                self.metadata.sort = Some(std::sync::Arc::new(pattern.clone()));
            }
        }
        Ok(())
    }

    pub(crate) fn bind_record_id(
        &mut self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        return_key: bool,
    ) -> Result<()> {
        if self.metadata.record_id || self.metadata.index_key || return_key {
            let (sequenced, clustered) = tx.record_layout(database, collection)?;
            self.metadata.record_id &= sequenced || clustered;
            self.metadata.clustered = clustered;
        }
        Ok(())
    }

    pub(crate) fn needs_record_id(&self) -> bool {
        self.metadata.record_id
    }

    pub(crate) fn needs_index_key(&self) -> bool {
        self.metadata.index_key
    }

    pub(crate) fn identifier_key(&mut self, express: bool) {
        if self.metadata.clustered {
            return;
        }
        // EXPRESS_IXSCAN supplies the original _id to returnKey.
        self.metadata.identifier = Some(if express {
            IdentifierKey::Stored
        } else {
            IdentifierKey::Comparison
        });
    }

    /// returnKey ignores ordinary projection fields but retains direct
    /// sortKey metadata paths, including dotted output paths.
    pub(crate) fn only_keys(&mut self) {
        fn keep(node: &mut Node) -> bool {
            node.children.retain_mut(|(_, child)| keep(child));
            !node.children.is_empty()
                || matches!(node.action, Some(Action::Computed(Expression::SortKey)))
        }
        if !keep(&mut self.root) {
            self.metadata.sort = None;
        }
        self.positional = None;
        self.include = false;
        self.metadata.only_keys = true;
        self.metadata.index_key = true;
        self.metadata.record_id = false;
    }

    pub(crate) fn key_without_document(&self) -> bool {
        self.metadata.only_keys
            && self.metadata.sort.is_none()
            && self.metadata.identifier.is_none()
    }

    pub(crate) fn apply_shared_record(
        &self,
        document: Document,
        query: &Query,
        id: Option<i64>,
        key: Option<Document>,
    ) -> Result<Value> {
        let score = self.score(&document, query)?;
        self.project(document, query, score, id, key)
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
        id: Option<i64>,
        mut key: Option<Document>,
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
        if let Some(source) = self.metadata.identifier.filter(|_| self.metadata.index_key) {
            if let Some(id) = document.get("_id") {
                key = Some(match source {
                    IdentifierKey::Stored => bson::doc! {"_id":id},
                    IdentifierKey::Comparison => crate::collation::identifier_key(id)?,
                });
            }
        }
        let sort_key = self
            .metadata
            .sort
            .as_ref()
            .map(|sort| sort.metadata_key(&document, score, query))
            .transpose()?;
        let document = if self.metadata.only_keys {
            key.take().unwrap_or_default()
        } else {
            document
        };
        if self.root.children.is_empty() {
            // An empty inclusion is the key projection of a collection scan.
            return Value::from_document(if self.include {
                Document::new()
            } else {
                document
            });
        }
        let record_id = if self.metadata.record_id {
            crate::clustered::record_id::metadata(&document, id, self.metadata.clustered)?
        } else {
            None
        };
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
        let mut root = match record_id {
            Some(id) => root.with_record_id(id),
            None => root,
        };
        if let Some(key) = key {
            root = root.with_index_key(Value::from_document(key)?);
        }
        if let Some(key) = sort_key {
            root = root.with_sort_key(key);
        }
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
