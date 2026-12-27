//! Aggregation projections share the projection tree but have distinct parsing
//! rules. Values remain shared until the pipeline's final document is written.
use super::*;
use crate::expression::Dependencies;
use crate::expression_value::{Data, Layout};
use bson::FieldPath;
use std::collections::{HashMap, HashSet};

type Memo = HashMap<(usize, usize), Option<Value>>;

impl Projection {
    /// A generated assignment holds an already parsed expression. Parsing
    /// its serialized form as projection syntax would split object fields.
    pub(crate) fn assignment(name: &str, expression: Expression) -> Result<Self> {
        let mut root = Node::default();
        root.insert(&[name.into()], Action::Computed(expression))?;
        Ok(Self {
            root,
            include: false,
            set_alias: false,
            positional: None,
            metadata: Default::default(),
        })
    }

    /// Internal dependency projections already have normalized, nonoverlapping
    /// paths and must not add an implicit identifier dependency.
    pub fn from_dependencies(dependencies: Dependencies) -> Result<Self> {
        let mut root = Node::default();
        for path in dependencies.paths {
            field_path(path.join_names("."))?;
            root.insert(&path, Action::Include)?;
        }
        Ok(Self {
            root,
            include: true,
            set_alias: false,
            positional: None,
            metadata: Default::default(),
        })
    }

    pub fn inclusion(&self) -> bool {
        self.include
    }

    /// Computed top-level fields hide their original value from later
    /// stages. A dotted assignment still depends on its parent structure.
    pub(crate) fn assigned_fields(&self) -> impl Iterator<Item = &bson::FieldName> {
        self.root.children.iter().filter_map(|(name, node)| {
            match &node.action {
                // An object assignment modifies the nested fields. Its
                // parent may still be requested by a later path dependency.
                Some(Action::Computed(Expression::Object { .. })) => None,
                Some(Action::Computed(_)) => Some(name),
                _ => None,
            }
        })
    }

    pub(crate) fn pipeline_project(&self) -> bool {
        // A $set/$addFields tree consists entirely of computed leaves.
        fn excludes(node: &Node) -> bool {
            matches!(node.action, Some(Action::Exclude))
                || node.children.iter().any(|(_, child)| excludes(child))
        }
        self.include || excludes(&self.root)
    }

    pub fn parsed_classic_group(&self) -> bool {
        fn visit(node: &Node) -> bool {
            matches!(&node.action, Some(Action::Computed(value)) if value.parsed_classic_group())
                || node.children.iter().any(|(_, child)| visit(child))
        }
        visit(&self.root)
    }

    pub fn dependencies(&mut self, dependencies: &mut Dependencies) -> bool {
        fn visit(
            node: &mut Node,
            path: &mut Vec<bson::FieldName>,
            dependencies: &mut Dependencies,
        ) {
            // A computed descendant preserves the array shape of each parent.
            if !path.is_empty() && !node.children.is_empty() && node.has_computed() {
                dependencies.insert(path);
            }
            match &mut node.action {
                Some(Action::Include) => dependencies.insert(path),
                Some(Action::Computed(expression)) => expression.dependencies(dependencies),
                _ => (),
            }
            for (name, child) in &mut node.children {
                path.push(name.clone());
                visit(child, path, dependencies);
                path.pop();
            }
        }
        visit(&mut self.root, &mut Vec::new(), dependencies);
        self.include
    }

    pub fn plain_pipeline_projection(&self) -> bool {
        !self.root.children.is_empty() && !self.root.has_computed()
    }

    pub fn source_projection(&self, expressions: bool) -> bool {
        self.plain_pipeline_projection() || (expressions && self.include)
    }

    pub fn renames_fields(&self) -> bool {
        fn renames(node: &Node) -> bool {
            matches!(&node.action, Some(Action::Computed(Expression::Field(source))) if source.len() == 1)
                || node.children.iter().any(|(_, child)| renames(child))
        }
        renames(&self.root)
    }

    /// Return the input path providing an unchanged projected value. A simple
    /// source-field rename can preserve a suffix; a dotted source expression
    /// may traverse arrays and is not interchangeable with a query path.
    pub fn input_path(&self, path: &[bson::FieldName]) -> Option<Vec<bson::FieldName>> {
        if self.root.children.is_empty() && !self.include {
            return Some(path.to_vec());
        }
        let mut node = &self.root;
        for (index, name) in path.iter().enumerate() {
            let Some(child) = node.child(name) else {
                return (!self.include).then(|| path.to_vec());
            };
            match &child.action {
                Some(Action::Include) => return Some(path.to_vec()),
                Some(Action::Computed(Expression::Field(source))) if source.len() == 1 => {
                    let mut result = source.to_vec();
                    result.extend_from_slice(&path[index + 1..]);
                    return Some(result);
                }
                Some(_) => return None,
                None => node = child,
            }
        }
        None
    }

    pub fn parse_pipeline(
        document: &Document,
        add_fields: bool,
        context: &Context,
    ) -> Result<Self> {
        if !add_fields && document.is_empty() {
            return Err(projection_error!(
                51272,
                "projection specification must have at least one field"
            ));
        }
        let mut parser = Parser {
            context: context.clone(),
            ..Parser::default()
        };
        parser.parse_aggregation(document, &[], add_fields)?;
        let include = !add_fields
            && parser
                .mode
                .unwrap_or(parser.meta || parser.id == Some(true));
        if include && parser.root.child("_id").is_none() {
            parser.root.insert(&["_id".into()], Action::Include)?;
        }
        Ok(Self {
            root: parser.root,
            set_alias: false,
            include,
            positional: None,
            metadata: Default::default(),
        })
    }

    pub fn parse_unset(paths: &[impl AsRef<[u8]>]) -> Result<Self> {
        let paths: Vec<_> = paths
            .iter()
            .map(|path| bson::FieldName::from(path.as_ref()))
            .collect();
        let mut root = Node::default();
        if paths.iter().any(|path| path.contains('\0')) {
            return Err(Error::new(
                9527900,
                "Location9527900",
                "$unset field contains NUL",
            ));
        }
        for path in paths {
            if path.ends_with(".$") || path.contains(".$.") {
                return Err(projection_error!(
                    31324,
                    "positional projection is not allowed in aggregation"
                ));
            }
            root.insert(&field_path(path)?, Action::Exclude)?;
        }
        Ok(Self {
            root,
            include: false,
            set_alias: false,
            positional: None,
            metadata: Default::default(),
        })
    }

    pub fn apply_pipeline(&self, input: &Value) -> Result<Value> {
        if self.root.children.is_empty() {
            return Ok(input.clone());
        }
        if self.include {
            self.root.cache_included_fields(input)?;
        }
        self.root
            .shared_document(Some(input), input, self.include, &mut Memo::new())
    }
}

impl Parser {
    fn parse_aggregation(
        &mut self,
        document: &Document,
        parent: &[bson::FieldName],
        add_fields: bool,
    ) -> Result<()> {
        for (name, value) in document {
            if !add_fields && (name.ends_with(".$") || name.contains(".$.")) {
                return Err(projection_error!(
                    31324,
                    "positional projection is not allowed in aggregation"
                ));
            }
            let mut path = parent.to_vec();
            path.extend(field_path(name)?);
            if path.len() > 200 {
                return Err(Error::new(
                    15,
                    "Overflow",
                    "projection nesting exceeds limit",
                ));
            }
            if let Bson::Document(nested) = value {
                if nested.is_empty() && !add_fields {
                    return Err(Error::from_bytes(
                        51270,
                        "Location51270",
                        [
                            b"Invalid empty sub-projection: ".as_slice(),
                            name.as_bytes(),
                        ]
                        .concat(),
                    ));
                }
                if add_fields && nested.len() > 1 && nested.keys().next().unwrap().starts_with('$')
                {
                    return Err(projection_error!(
                        40181,
                        "added-field expression needs exactly one field"
                    ));
                }
                if !nested.is_empty()
                    && ((!add_fields && nested.len() != 1)
                        || !nested.keys().next().unwrap().starts_with('$'))
                {
                    self.parse_aggregation(nested, &path, add_fields)?;
                    continue;
                }
            }
            let action = if !add_fields && (matches!(value, Bson::Boolean(_)) || rank(value) == 10)
            {
                if matches!(value, Bson::Boolean(false))
                    || (rank(value) == 10 && compare(value, &Bson::Int32(0))? == Ordering::Equal)
                {
                    Action::Exclude
                } else {
                    Action::Include
                }
            } else {
                Action::Computed(Expression::parse(value, &self.context).map_err(|error| {
                    if !add_fields
                        && error.code == 168
                        && value.as_document().is_some_and(|document| {
                            document.keys().next().is_some_and(|name| {
                                name != "$elemMatch"
                                    && !name
                                        .as_str()
                                        .is_some_and(crate::aggregation_names::expression)
                            })
                        })
                    {
                        let name = value.as_document().unwrap().keys().next().unwrap();
                        Error::from_bytes(
                            31325,
                            "Location31325",
                            [b"Unknown expression ".as_slice(), name.as_bytes()].concat(),
                        )
                    } else {
                        error
                    }
                })?)
            };
            let kind = match action {
                Action::Include => 1,
                Action::Exclude => 0,
                ref action if action.is_metadata() => 3,
                _ => 2,
            };
            self.root.insert(&path, action).map_err(|error| {
                if add_fields {
                    projection_error!(40176, "conflicting paths in added fields")
                } else {
                    error
                }
            })?;
            if add_fields {
                continue;
            }
            // A direct $meta field permits either projection mode. With no
            // other fields, $project includes only the computed metadata and
            // the implicit identifier, unlike the find projection default.
            if kind == 3 {
                self.meta = true;
                continue;
            }
            if kind < 2 && path.as_slice() == ["_id"] {
                self.id = Some(kind == 1);
                continue;
            }
            match (kind, self.mode) {
                (0, Some(true)) => {
                    return Err(projection_error!(
                        31254,
                        "cannot exclude a field in an inclusion projection"
                    ))
                }
                (1, Some(false)) => {
                    return Err(projection_error!(
                        31253,
                        format!(
                            "Cannot do inclusion on field {} in exclusion projection",
                            path.join_names(".")
                        )
                    ))
                }
                (2, Some(false)) => {
                    return Err(projection_error!(
                        31310,
                        "cannot use computed fields in an exclusion projection"
                    ))
                }
                _ => self.mode = Some(kind != 0),
            }
        }
        Ok(())
    }
}

impl Node {
    fn cache_included_fields(&self, input: &Value) -> Result<()> {
        // Inclusion reads precede computed expressions. In particular a ROOT
        // copy must retain the cache populated by ordinary included fields.
        let mut pending = vec![(self, input)];
        let mut visited = HashSet::new();
        while let Some((node, value)) = pending.pop() {
            crate::session_cache::check_interrupt()?;
            if !visited.insert((node as *const Self as usize, value.identity())) {
                continue;
            }
            match value.data() {
                Data::Object { fields, .. } => {
                    for (name, field) in fields {
                        if let Some(child) = node.child(name).filter(|child| {
                            child.has_ordinary() && !matches!(child.action, Some(Action::Exclude))
                        }) {
                            value.cache_field(name);
                            if child.action.is_none() {
                                pending.push((child, field));
                            }
                        }
                    }
                }
                Data::Array(values) => pending.extend(values.iter().map(|value| (node, value))),
                _ => (),
            }
        }
        Ok(())
    }

    fn shared_document(
        &self,
        input: Option<&Value>,
        root: &Value,
        include: bool,
        memo: &mut Memo,
    ) -> Result<Value> {
        let fields = input.and_then(Value::fields).unwrap_or(&[]);
        // Expressions execute in specification order, even when their output
        // fields already occur in a different order in the input document.
        // Reuse the memoized values below to preserve output field positions.
        for (name, node) in &self.children {
            if node.has_computed() {
                let original = fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value);
                node.shared_value(original, root, include, memo)?;
            }
        }
        let reserved = if include && input.is_some() {
            self.children
                .iter()
                .filter(|(_, child)| !matches!(child.action, Some(Action::Exclude)))
                .count()
        } else {
            0
        };
        let mut layout = Layout::reserved(reserved);
        let mut output = Vec::new();
        let mut emitted = HashSet::new();
        for (name, value) in fields {
            let selected = match self.child(name) {
                Some(node) if !include || node.has_ordinary() => {
                    node.shared_value(Some(value), root, include, memo)?
                }
                None if !include => Some(value.clone()),
                _ => None,
            };
            if let Some(value) = selected {
                layout.insert(name);
                emitted.insert(name.as_bytes());
                output.push((name.clone(), value));
            }
        }
        for (name, node) in &self.children {
            if node.has_computed() && !emitted.contains(name.as_bytes()) {
                layout.insert(name);
                let original = fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value);
                if let Some(value) = node.shared_value(original, root, include, memo)? {
                    output.push((name.clone(), value));
                }
            }
        }
        Ok(Value::object_with_layout(output, layout))
    }

    fn shared_value(
        &self,
        value: Option<&Value>,
        root: &Value,
        include: bool,
        memo: &mut Memo,
    ) -> Result<Option<Value>> {
        let key = (
            self as *const Self as usize,
            value.map_or(0, Value::identity),
        );
        if let Some(result) = memo.get(&key) {
            return Ok(result.clone());
        }
        let result = match &self.action {
            Some(Action::Include) => value.cloned(),
            Some(Action::Exclude) => None,
            Some(Action::Computed(expression)) => expression.evaluate(root, None)?,
            Some(Action::Slice { .. } | Action::Element(_)) => {
                unreachable!("find-only action in aggregation")
            }
            None => match value.map(Value::data) {
                Some(Data::Object { .. }) => {
                    Some(self.shared_document(value, root, include, memo)?)
                }
                Some(Data::Array(values)) => {
                    let mut output = Vec::new();
                    for value in values {
                        if let Some(value) = self.shared_value(Some(value), root, include, memo)? {
                            output.push(value);
                        }
                    }
                    Some(Value::array(output))
                }
                _ if self.has_computed() => Some(self.shared_document(None, root, include, memo)?),
                _ if !include => value.cloned(),
                _ => None,
            },
        };
        memo.insert(key, result.clone());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn source_inclusions_are_cached_before_root_copies() {
        let limit: usize = 4 * 1024 * 1024;
        // The reference cursor crosses its source buffer limit at these input
        // lengths. The existing differential source_memory cases exercise
        // collection drops and inserts immediately on either side.
        for (spec, length) in [
            (doc! {"r":"$$ROOT"}, limit - 516),
            (doc! {"a":1,"r":"$$ROOT","_id":0}, 1_397_913),
        ] {
            let projection = Projection::parse_pipeline(&spec, false, &Context::default()).unwrap();
            for offset in [-1isize, 0, 1] {
                let input = Value::from_document(doc! {"_id":0,"a":"x".repeat(length.checked_add_signed(offset).unwrap()),"pad":1}).unwrap();
                input.enable_cursor_cache();
                let output = projection.apply_pipeline(&input).unwrap();
                assert_eq!(
                    output.cursor_bytes() > limit,
                    offset == 1,
                    "{spec:?}, offset {offset}, bytes {}",
                    output.cursor_bytes()
                );
            }
        }
    }
}
