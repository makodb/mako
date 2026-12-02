//! Find projection parsing and execution. The stored document remains the
//! input for every computed field, even after other fields have been projected.
use crate::compare::{compare, rank};
use crate::error::{Error, Result};
use crate::expression::{field_path, slice, Context, Expression};
use crate::expression_value::Value;
use crate::key::numeric_i32;
use crate::query::{ElementMatcher, Query};
use bson::{Bson, Document};
use std::cmp::Ordering;

macro_rules! projection_error {
    ($code:literal, $message:expr) => {
        Error::new($code, concat!("Location", stringify!($code)), $message)
    };
}

#[path = "projection_pipeline.rs"]
mod pipeline;

#[path = "projection_find.rs"]
mod find;

#[derive(Clone)]
pub(crate) struct Projection {
    root: Node,
    include: bool,
    positional: Option<Vec<String>>,
}

#[derive(Clone, Default)]
struct Node {
    children: Vec<(String, Node)>,
    action: Option<Action>,
}

#[derive(Clone)]
enum Action {
    Include,
    Exclude,
    Slice { skip: i64, limit: usize },
    Element(ElementMatcher),
    Computed(Expression),
}

#[derive(Default)]
struct Parser {
    context: Context,
    root: Node,
    mode: Option<bool>,
    id: Option<bool>,
    slices: bool,
    elements: bool,
    positional: Option<Vec<String>>,
}

#[derive(Clone, Copy)]
struct Selection<'a> {
    path: &'a [String],
    index: Option<usize>,
}

impl Projection {
    pub fn parse(document: &Document) -> Result<Self> {
        Self::parse_with_context(document, &Context::default().for_query())
    }

    pub fn parse_with_context(document: &Document, context: &Context) -> Result<Self> {
        let mut projection = Self::parse_unoptimized(document, context)?;
        projection.optimize()?;
        Ok(projection)
    }

    pub fn optimize(&mut self) -> Result<()> {
        self.root.optimize()
    }

    pub fn validate_serialization_depth(&self, pipeline: bool) -> Result<()> {
        fn visit(node: &Node, depth: usize, pipeline: bool) -> Result<()> {
            if let Some(Action::Computed(expression)) = &node.action {
                expression.validate_serialization_depth(if pipeline { depth } else { 0 })?;
            }
            for (_, child) in &node.children {
                visit(child, depth.saturating_add(1), pipeline)?;
            }
            Ok(())
        }
        visit(&self.root, 0, pipeline)
    }

    pub fn reparse_constants(&mut self) {
        fn visit(node: &mut Node) {
            if let Some(Action::Computed(expression)) = &mut node.action {
                expression.reparse_constants();
            }
            for (_, child) in &mut node.children {
                visit(child);
            }
        }
        visit(&mut self.root);
    }

    pub fn parse_unoptimized(document: &Document, context: &Context) -> Result<Self> {
        let mut parser = Parser {
            context: context.clone(),
            ..Parser::default()
        };
        parser.parse(document, &[])?;
        let include = parser.mode.unwrap_or_else(|| {
            if parser.slices {
                parser.id == Some(true)
            } else {
                parser.elements || parser.id == Some(true)
            }
        });
        if include && parser.root.child("_id").is_none() {
            parser.root.children.push((
                "_id".into(),
                Node {
                    children: Vec::new(),
                    action: Some(Action::Include),
                },
            ));
        }
        Ok(Self {
            root: parser.root,
            include,
            positional: parser.positional,
        })
    }

    /// The reference can move a simple field projection before sorting when
    /// that projection preserves every sort field. Dotted and computed
    /// projections need a wider planner audit before applying this shortcut.
    pub fn preserves_sort_path(&self, path: &[String]) -> bool {
        if self.positional.is_some()
            || self
                .root
                .children
                .iter()
                .any(|(_, node)| !matches!(node.action, Some(Action::Include | Action::Exclude)))
        {
            return false;
        }
        match self.root.child(&path[0]) {
            Some(node) => matches!(node.action, Some(Action::Include)),
            None => !self.include,
        }
    }

    pub fn prune_for_sort(&self, document: Document) -> Document {
        document
            .into_iter()
            .filter(|(name, _)| match self.root.child(name) {
                Some(node) => !matches!(node.action, Some(Action::Exclude)),
                None => !self.include,
            })
            .collect()
    }

    pub fn needs_position(&self) -> bool {
        self.positional.is_some()
    }

    pub fn cache_fields(&self) -> Vec<String> {
        fn requires_document(node: &Node) -> bool {
            matches!(node.action, Some(Action::Slice { .. } | Action::Element(_)))
                || node
                    .children
                    .iter()
                    .any(|(_, child)| requires_document(child))
        }
        if !self.include || self.positional.is_some() || requires_document(&self.root) {
            return Vec::new();
        }
        let mut dependencies = crate::expression::Dependencies::default();
        self.clone().dependencies(&mut dependencies);
        if dependencies.whole {
            Vec::new()
        } else {
            dependencies
                .paths
                .into_iter()
                .map(|path| path.join("."))
                .collect()
        }
    }

    pub fn apply(&self, document: Document, query: &Query) -> Result<Document> {
        let Bson::Document(output) = self
            .apply_shared(document, query)?
            .materialize(crate::expression::MAX_RESULT_BYTES)?
        else {
            unreachable!("find projection produces a document")
        };
        Ok(output)
    }
}

impl Parser {
    fn parse(&mut self, document: &Document, parent: &[String]) -> Result<()> {
        for (name, value) in document {
            let positional = name.ends_with(".$");
            if positional || name.contains(".$.") {
                if name.contains(".$.") {
                    return Err(projection_error!(
                        31394,
                        "positional projection must end the path"
                    ));
                }
                if matches!(value, Bson::Document(_)) {
                    return Err(projection_error!(
                        31271,
                        "positional projection cannot use an expression or object"
                    ));
                }
                if !matches!(value, Bson::Boolean(_)) && rank(value) != 10 {
                    return Err(projection_error!(
                        31308,
                        "positional projection cannot use a literal"
                    ));
                }
                if matches!(value, Bson::Boolean(false))
                    || (rank(value) == 10 && compare(value, &Bson::Int32(0))? == Ordering::Equal)
                {
                    return Err(projection_error!(
                        31395,
                        "positional projection cannot exclude a field"
                    ));
                }
                if self.positional.is_some() {
                    return Err(projection_error!(
                        31276,
                        "only one positional projection is allowed"
                    ));
                }
                if self.elements {
                    return Err(projection_error!(
                        31256,
                        "positional projection cannot follow $elemMatch"
                    ));
                }
                if name == ".$" {
                    return Err(projection_error!(
                        5392900,
                        "positional projection needs an array field"
                    ));
                }
            }
            let mut path = parent.to_vec();
            path.extend(field_path(if positional {
                &name[..name.len() - 2]
            } else {
                name
            })?);
            if path.len() > 200 {
                return Err(Error::new(
                    15,
                    "Overflow",
                    "projection nesting exceeds limit",
                ));
            }
            if let Bson::Document(nested) = value {
                if nested.is_empty() {
                    return Err(projection_error!(51270, "empty nested projection"));
                }
                if nested.len() != 1 || !nested.keys().next().unwrap().starts_with('$') {
                    self.parse(nested, &path)?;
                    continue;
                }
            }
            let action = match value {
                Bson::Boolean(value) => {
                    if *value {
                        Action::Include
                    } else {
                        Action::Exclude
                    }
                }
                value if rank(value) == 10 => {
                    if compare(value, &Bson::Int32(0))? == Ordering::Equal {
                        Action::Exclude
                    } else {
                        Action::Include
                    }
                }
                Bson::Document(document) if document.contains_key("$slice") => {
                    let argument = &document["$slice"];
                    if let Some(count) = numeric_i32(argument)? {
                        Action::Slice {
                            skip: if count < 0 { i64::from(count) } else { 0 },
                            limit: count.unsigned_abs() as usize,
                        }
                    } else if let Bson::Array(values) = argument {
                        let pair = if let [skip, limit] = values.as_slice() {
                            numeric_i32(skip)?
                                .zip(numeric_i32(limit)?)
                                .filter(|(_, limit)| *limit > 0)
                        } else {
                            None
                        };
                        if let Some((skip, limit)) = pair {
                            Action::Slice {
                                skip: i64::from(skip),
                                limit: limit as usize,
                            }
                        } else {
                            Action::Computed(Expression::parse(value, &self.context)?)
                        }
                    } else {
                        Action::Computed(Expression::parse(value, &self.context)?)
                    }
                }
                Bson::Document(document) if document.contains_key("$elemMatch") => {
                    if self.positional.is_some() {
                        return Err(projection_error!(
                            31255,
                            "$elemMatch cannot follow positional projection"
                        ));
                    }
                    if path.len() != 1 {
                        return Err(projection_error!(
                            31275,
                            "$elemMatch projection cannot target a nested field"
                        ));
                    }
                    let condition = document["$elemMatch"].as_document().ok_or_else(|| {
                        projection_error!(31274, "$elemMatch projection needs an object")
                    })?;
                    let matcher = ElementMatcher::parse(condition)?;
                    Action::Element(matcher)
                }
                Bson::Document(document) if document.contains_key("$meta") => {
                    if document.get_str("$meta") == Ok("textScore") {
                        return Err(projection_error!(
                            40218,
                            "text score metadata is unavailable"
                        ));
                    }
                    return Err(Error::unsupported("projection metadata is not implemented"));
                }
                Bson::Document(document) if document.contains_key("$") => {
                    return Err(projection_error!(31325, "unknown projection expression $"));
                }
                _ => {
                    Action::Computed(Expression::parse(value, &self.context).map_err(|error| {
                        if error.code == 168
                            && value
                                .as_document()
                                .and_then(|document| document.keys().next())
                                .is_some_and(|name| {
                                    name.starts_with('$')
                                        && !crate::aggregation_names::expression(name)
                                })
                        {
                            projection_error!(31325, "unknown projection expression")
                        } else {
                            error
                        }
                    })?)
                }
            };
            let kind = match &action {
                Action::Include => 1,
                Action::Exclude => 0,
                Action::Slice { .. } => 2,
                Action::Element(_) => 3,
                Action::Computed(_) => 4,
            };
            // A path collision is reported before a conflicting projection mode.
            self.root.insert(&path, action)?;
            if positional {
                self.positional = Some(path.clone());
            }
            let id = !positional && path.as_slice() == ["_id"];
            match kind {
                0 | 1 if id => self.id = Some(kind == 1),
                0 => {
                    if self.mode == Some(true) {
                        return Err(projection_error!(
                            31254,
                            "cannot exclude a field in an inclusion projection"
                        ));
                    }
                    self.mode = Some(false);
                }
                1 => {
                    if self.mode == Some(false) {
                        return Err(projection_error!(
                            31253,
                            "cannot include a field in an exclusion projection"
                        ));
                    }
                    self.mode = Some(true);
                }
                2 => self.slices = true,
                3 => self.elements = true,
                4 => {
                    if self.mode == Some(false) {
                        return Err(projection_error!(
                            31252,
                            "cannot use computed fields in an exclusion projection"
                        ));
                    }
                    self.mode = Some(true);
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }
}

impl Node {
    fn optimize(&mut self) -> Result<()> {
        if let Some(Action::Computed(expression)) = &mut self.action {
            *expression = std::mem::replace(expression, Expression::Remove).optimize()?;
        }
        for (_, child) in &mut self.children {
            child.optimize()?;
        }
        Ok(())
    }

    fn child(&self, name: &str) -> Option<&Self> {
        self.children
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    fn insert(&mut self, path: &[String], action: Action) -> Result<()> {
        if self.action.is_some() {
            return Err(projection_error!(
                31249,
                "projection path collides with an ancestor"
            ));
        }
        let position = self
            .children
            .iter()
            .position(|(name, _)| name == &path[0])
            .unwrap_or_else(|| {
                self.children.push((path[0].clone(), Self::default()));
                self.children.len() - 1
            });
        let child = &mut self.children[position].1;
        if path.len() == 1 {
            if child.action.is_some() || !child.children.is_empty() {
                return Err(projection_error!(31250, "projection path collision"));
            }
            child.action = Some(action);
            Ok(())
        } else {
            child.insert(&path[1..], action)
        }
    }

    fn has_ordinary(&self) -> bool {
        matches!(
            self.action,
            Some(Action::Include | Action::Exclude | Action::Slice { .. })
        ) || self.children.iter().any(|(_, child)| child.has_ordinary())
    }

    fn has_computed(&self) -> bool {
        matches!(self.action, Some(Action::Computed(_)))
            || self.children.iter().any(|(_, child)| child.has_computed())
    }
}
