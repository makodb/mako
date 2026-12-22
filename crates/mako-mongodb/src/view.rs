//! Stored view definitions and validation independent of query execution.
use crate::{
    error::{Error, Result},
    expression::Context,
};
use bson::{doc, Bson, Document};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub(crate) struct Definition {
    pub name: String,
    pub source: String,
    pub pipeline: Vec<Bson>,
    pub collation: Option<Document>,
}

#[derive(Default)]
pub(crate) struct Options {
    pub source: Option<String>,
    pub pipeline: Option<Vec<Bson>>,
}

impl Options {
    pub fn field(&mut self, key: &bson::FieldName, value: &Bson, name: &str) -> Result<()> {
        match key.as_str() {
            Some("viewOn") if !matches!(value, Bson::Null | Bson::Undefined) => {
                let value = value.as_str().ok_or_else(|| {
                    crate::ddl_request::wrong_type(&format!("{name}.viewOn"), value, "string")
                })?;
                if value.is_empty() {
                    return Err(Error::bad_value("'viewOn' cannot be empty"));
                }
                self.source = Some(value.to_owned());
            }
            Some("pipeline") if !matches!(value, Bson::Null | Bson::Undefined) => {
                let values = value.as_array().ok_or_else(|| {
                    crate::ddl_request::wrong_type(&format!("{name}.pipeline"), value, "array")
                })?;
                for (index, value) in values.iter().enumerate() {
                    if value.as_document().is_none() {
                        return Err(crate::ddl_request::wrong_type(
                            &format!("{name}.pipeline.{index}"),
                            value,
                            "object",
                        ));
                    }
                }
                self.pipeline = Some(values.clone());
            }
            _ => (),
        }
        Ok(())
    }

    pub fn parse(command: &Document, name: &str) -> Result<Self> {
        let mut options = Self::default();
        for (key, value) in command {
            options.field(key, value, name)?;
        }
        if name == "create" && options.source.is_none() && options.pipeline.is_some() {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "'pipeline' requires 'viewOn' to also be specified",
            ));
        }
        Ok(options)
    }
}

impl Definition {
    pub(crate) fn read_only_error(&self, database: &str) -> Error {
        if self.source.strip_prefix(crate::timeseries::PREFIX) == Some(self.name.as_str())
            && self
                .pipeline
                .first()
                .and_then(Bson::as_document)
                .is_some_and(|stage| stage.contains_key("$_internalUnpackBucket"))
        {
            return Error::new(
                166,
                "CommandNotSupportedOnView",
                format!(
                    "Taking {database}.{} lock for timeseries is not allowed",
                    self.name
                ),
            );
        }
        read_only(database, &self.name)
    }

    pub fn validate_source(&self) -> Result<()> {
        if self.source.contains(['$', '\0']) || self.source.starts_with('.') {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("invalid name for 'viewOn': {}", self.source),
            ));
        }
        Ok(())
    }

    pub fn ordering(&self) -> Result<crate::collation::Collation> {
        crate::collation::Collation::for_read(self.collation.as_ref())
    }

    pub(crate) fn check_ordering(&self, foreign_database: Option<&str>) -> Result<()> {
        if crate::collation::current().spec() != self.collation.as_ref() {
            let namespace = foreign_database
                .map(|database| format!("{database}.{}", self.name))
                .unwrap_or_default();
            return Err(Error::new(
                167,
                "OptionNotSupportedOnView",
                format!("Cannot override a view's default collation{namespace}"),
            ));
        }
        Ok(())
    }

    pub(crate) fn options(&self) -> Document {
        let mut options = doc! {"viewOn":&self.source,"pipeline":self.pipeline.clone()};
        if let Some(locale) = &self.collation {
            options.insert("collation", locale);
        }
        options
    }

    pub fn document(&self, database: &str) -> Document {
        let mut document = doc! {"_id":format!("{database}.{}",self.name)};
        document.extend(self.options());
        document
    }

    pub fn decode(database: &str, document: &Document) -> Result<Self> {
        let invalid = || {
            Error::new(
                182,
                "InvalidViewDefinition",
                "invalid view definition in system.views",
            )
        };
        let namespace = document.get_str("_id").map_err(|_| invalid())?;
        let name = namespace
            .strip_prefix(&format!("{database}."))
            .ok_or_else(invalid)?;
        let source = document.get_str("viewOn").map_err(|_| invalid())?;
        let pipeline = document.get_array("pipeline").map_err(|_| invalid())?;
        if name.is_empty()
            || source.is_empty()
            || pipeline.iter().any(|stage| stage.as_document().is_none())
        {
            return Err(invalid());
        }
        Ok(Self {
            name: name.into(),
            source: source.into(),
            pipeline: pipeline.clone(),
            collation: document
                .get("collation")
                .map(|value| {
                    let spec = value.as_document().ok_or_else(invalid)?;
                    let locale = crate::collation::Collation::parse(spec).map_err(|_| invalid())?;
                    locale.spec().cloned().ok_or_else(invalid)
                })
                .transpose()?,
        })
    }

    pub fn information(&self, name_only: bool) -> Document {
        if name_only {
            doc! {"name":&self.name,"type":"view"}
        } else {
            doc! {"name":&self.name,"type":"view","options":self.options(),"info":{"readOnly":true}}
        }
    }

    pub fn validate_pipeline(&self, database: &str, context: &Context) -> Result<()> {
        let _scope = self.ordering()?.enter();
        // Envelope errors precede the view-specific pipeline context.
        crate::pipeline_stage::validate_envelope(&self.pipeline)?;
        let context_message = format!("Invalid pipeline for view {database}.{}", self.name);
        for (index, stage) in self.pipeline.iter().enumerate() {
            let name = stage.as_document().unwrap().keys().next().unwrap();
            if name == "$out" || name == "$merge" {
                return Err(Error::new(167, "OptionNotSupportedOnView", format!(
                    "The aggregation stage {name} in location {index} of the pipeline cannot be used in the view definition of {database}.{} because it writes to disk", self.name)).with_context(&context_message));
            }
            if name == "$documents" {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "'$documents' can only be run with {aggregate: 1}",
                )
                .with_context(&context_message));
            }
        }
        crate::aggregate::Pipeline::validate_view(&self.pipeline, context)
            .map_err(|error| error.with_context(&context_message))
    }

    pub fn equivalent(
        &self,
        database: &str,
        other: Option<&Definition>,
        requested: Option<&Document>,
    ) -> Result<()> {
        let source = other.map_or("", |view| view.source.as_str());
        let pipeline = other.map_or(&[][..], |view| view.pipeline.as_slice());
        let prefix = format!("namespace {database}.{} already exists, but ", self.name);
        if self.source != source {
            let requested = if source.is_empty() {
                database.into()
            } else {
                format!("{database}.{source}")
            };
            return Err(Error::new(
                48,
                "NamespaceExists",
                format!(
                    "{prefix}is a view on {database}.{} rather than {requested}",
                    self.source
                ),
            ));
        }
        if self.pipeline != pipeline {
            let mut message = format!("{prefix}with pipeline ").into_bytes();
            crate::bson_diagnostic::array_object(&mut message, &self.pipeline)?;
            message.extend_from_slice(b" rather than ");
            crate::bson_diagnostic::array_object(&mut message, pipeline)?;
            return Err(Error::from_bytes(48, "NamespaceExists", message));
        }
        if self.collation.as_ref() != other.and_then(|view| view.collation.as_ref()) {
            let mut message = format!("{prefix}with collation: ").into_bytes();
            crate::bson_diagnostic::document(
                &mut message,
                self.collation.as_ref().unwrap_or(&Document::new()),
            )?;
            message.extend_from_slice(b" rather than ");
            let typed = requested
                .map(|raw| crate::collation::creation_options(raw, "create.collation"))
                .transpose()?
                .unwrap_or_default();
            crate::bson_diagnostic::document(&mut message, &typed)?;
            return Err(Error::from_bytes(48, "NamespaceExists", message));
        }
        Ok(())
    }

    fn references(&self) -> BTreeSet<String> {
        let mut references = Self::pipeline_references(&self.pipeline);
        references.insert(self.source.clone());
        references
    }

    pub(crate) fn pipeline_references(pipeline: &[Bson]) -> BTreeSet<String> {
        let mut references = BTreeSet::new();
        let mut pending = vec![pipeline];
        while let Some(stages) = pending.pop() {
            for stage in stages {
                let Some(stage) = stage.as_document() else {
                    continue;
                };
                if let Ok(lookup) = stage.get_document("$lookup") {
                    if let Ok(name) = lookup.get_str("from") {
                        references.insert(name.into());
                    }
                    if let Ok(stages) = lookup.get_array("pipeline") {
                        pending.push(stages);
                    }
                }
                if let Ok(facets) = stage.get_document("$facet") {
                    for value in facets.values() {
                        if let Some(stages) = value.as_array() {
                            pending.push(stages);
                        }
                    }
                }
                if let Some(union) = stage.get("$unionWith") {
                    if let Some(name) = union.as_str() {
                        references.insert(name.into());
                    }
                    if let Some(union) = union.as_document() {
                        if let Ok(name) = union.get_str("coll") {
                            references.insert(name.into());
                        }
                        if let Ok(stages) = union.get_array("pipeline") {
                            pending.push(stages);
                        }
                    }
                }
                if let Ok(graph) = stage.get_document("$graphLookup") {
                    if let Ok(name) = graph.get_str("from") {
                        references.insert(name.into());
                    }
                }
            }
        }
        references
    }
}

pub(crate) fn read_only(database: &str, collection: &str) -> Error {
    Error::new(
        166,
        "CommandNotSupportedOnView",
        format!("Namespace {database}.{collection} is a view, not a collection"),
    )
    .before_execution()
}

pub(crate) fn depth_error() -> Error {
    Error::new(
        165,
        "ViewDepthLimitExceeded",
        "View depth limit exceeded; maximum depth is 20",
    )
}

pub(crate) fn validate_graph(
    database: &str,
    changed: &str,
    views: &BTreeMap<String, Definition>,
) -> Result<()> {
    fn walk(
        database: &str,
        start: &str,
        current: &str,
        views: &BTreeMap<String, Definition>,
        path: &mut Vec<String>,
        memo: &mut BTreeMap<String, (usize, usize)>,
    ) -> Result<(usize, usize)> {
        crate::session_cache::check_interrupt()?;
        if !path.is_empty() && current == start {
            let mut cycle = vec![
                format!("{database}.{current}"),
                format!("{database}.{current}"),
            ];
            cycle.extend(path.iter().rev().map(|name| format!("{database}.{name}")));
            return Err(Error::new(
                5,
                "GraphContainsCycle",
                format!("View cycle detected: {}", cycle.join(" => ")),
            ));
        }
        if path.len() > 20 {
            return Err(depth_error());
        }
        let Some(view) = views.get(current) else {
            return Ok((0, 0));
        };
        if let Some(result) = memo.get(current) {
            return Ok(*result);
        }
        path.push(current.into());
        let mut height = 0;
        let mut size = 0;
        for child in view.references() {
            let (child_height, child_size) = walk(database, start, &child, views, path, memo)?;
            height = height.max(child_height);
            size = size.max(child_size);
        }
        path.pop();
        height += 1;
        if height > 20 {
            return Err(depth_error());
        }
        for stage in &view.pipeline {
            size = size.saturating_add(
                crate::codec::encode(stage.as_document().unwrap())
                    .map_err(|error| Error::new(1, "InternalError", error.to_string()))?
                    .len(),
            );
        }
        if size > 16_000_000 {
            return Err(Error::new(195,"ViewPipelineMaxSizeExceeded","Operation would result in a resolved view pipeline that exceeds the maximum size of 16000000 bytes"));
        }
        memo.insert(current.into(), (height, size));
        Ok((height, size))
    }
    walk(
        database,
        changed,
        changed,
        views,
        &mut Vec::new(),
        &mut BTreeMap::new(),
    )?;
    let mut memo = BTreeMap::new();
    for name in views.keys() {
        walk(database, name, name, views, &mut Vec::new(), &mut memo)?;
    }
    if let Some(view) = views.get(changed) {
        for source in view.references() {
            if views
                .get(&source)
                .is_some_and(|target| target.collation != view.collation)
            {
                return Err(Error::new(167, "OptionNotSupportedOnView",
                    format!("View {database}.{changed} has conflicting collation with view {database}.{source}")));
            }
        }
        // A reference may predate the target. Validate incoming edges when
        // the missing name becomes a view.
        for (name, parent) in views {
            if parent.collation != view.collation && parent.references().contains(changed) {
                return Err(Error::new(167, "OptionNotSupportedOnView",
                    format!("View {database}.{changed} has a collation that does not match the collation of view {database}.{name}")));
            }
        }
    }
    Ok(())
}
