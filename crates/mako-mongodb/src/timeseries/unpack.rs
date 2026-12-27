//! Stream the measurements of one bucket through a pipeline. Keep the
//! compressed input and the decoder state across getMore boundaries.
use super::{column::Column, SPAN};
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    expression::{Context, MAX_RESULT_BYTES},
    expression_value::Value,
    query::Query,
};
use bson::{doc, Bson, Document, FieldName};
use std::collections::HashSet;

macro_rules! location {
    ($code:literal, $($args:tt)*) => {
        Error::new($code, concat!("Location", stringify!($code)), format!($($args)*))
    };
}

pub(crate) struct Unpack {
    time: String,
    pub(crate) meta: Option<String>,
    selection: Option<Selection>,
    computed: Vec<String>,
    event: Option<Query>,
    filter_span: Option<i64>,
    whole: Option<Query>,
    explanation: Document,
    pending: Option<Rows>,
    all: bool,
}

struct Selection {
    include: bool,
    names: HashSet<FieldName>,
}

fn fields(value: &Bson, computed: bool) -> Result<Vec<String>> {
    let Some(list) = value.as_array() else {
        let ty = bson_type_name(value);
        return Err(if computed {
            location!(
                5509900,
                "computedMetaProjFields field must be an array, got: {ty}"
            )
        } else {
            location!(
                5346501,
                "include or exclude field must be an array, got: {ty}"
            )
        });
    };
    list.iter()
        .map(|entry| {
            let Some(name) = entry.as_str() else {
                let ty = bson_type_name(entry);
                return Err(if computed {
                    location!(
                        5509901,
                        "computedMetaProjFields field element must be a string, got: {ty}"
                    )
                } else {
                    location!(
                        5346502,
                        "include or exclude field element must be a string, got: {ty}"
                    )
                });
            };
            if name.contains('\0') {
                return Err(if computed {
                    location!(
                        9568706,
                        "computedMetaProjFields field must not contain an embedded null byte"
                    )
                } else {
                    location!(
                        9568705,
                        "include or exclude field element must not contain an embedded null byte"
                    )
                });
            }
            if name.contains('.') {
                return Err(if computed {
                    location!(
                        5509902,
                        "computedMetaProjFields field element must be a single-element field path"
                    )
                } else {
                    location!(
                        5346503,
                        "include or exclude field element must be a single-element field path"
                    )
                });
            }
            Ok(name.to_owned())
        })
        .collect()
}

impl Unpack {
    pub(crate) fn parse(value: &Bson, ctx: &Context) -> Result<Self> {
        let spec = value.as_document().ok_or_else(|| {
            location!(
                5346500,
                "$_internalUnpackBucket specification must be an object, got: {}",
                bson_type_name(value)
            )
        })?;
        let (mut time, mut meta, mut span) = (None, None, None);
        let (mut selection, mut computed, mut event, mut whole) = (None, Vec::new(), None, None);
        let mut explanation = Document::new();
        for (k, v) in spec {
            let ty = bson_type_name(v);
            macro_rules! flag {
                ($code:literal, $name:literal) => {
                    if v.as_bool().is_none() {
                        return Err(location!(
                            $code,
                            "{} field must be a bool, got: {ty}",
                            $name
                        ));
                    }
                };
            }
            match k.as_str() {
                Some("timeField") => {
                    let name = v.as_str().ok_or_else(|| {
                        location!(5346504, "timeField field must be a string, got: {ty}")
                    })?;
                    if name.contains('\0') {
                        return Err(location!(
                            9568701,
                            "timeField must not contain an embedded null byte"
                        ));
                    }
                    time = Some(name.to_owned());
                }
                Some("metaField") => {
                    let name = v.as_str().ok_or_else(|| {
                        location!(5346505, "metaField field must be a string, got: {ty}")
                    })?;
                    if name.contains('\0') {
                        return Err(location!(
                            9568702,
                            "metaField field must not contain an embedded null byte"
                        ));
                    }
                    if name.contains('.') {
                        return Err(location!(
                            5545700,
                            "metaField field must be a single-element field path"
                        ));
                    }
                    meta = Some(name.to_owned());
                }
                Some(SPAN) => {
                    let seconds = v.as_i32().ok_or_else(|| {
                        location!(
                            5510600,
                            "bucketMaxSpanSeconds field must be an integer, got: {ty}"
                        )
                    })?;
                    if seconds <= 0 {
                        return Err(location!(
                            5510601,
                            "bucketMaxSpanSeconds field must be greater than zero"
                        ));
                    }
                    span = Some(seconds);
                }
                Some("include" | "exclude") => {
                    if selection.is_some() {
                        return Err(location!(5408000,"The $_internalUnpackBucket stage expects at most one of include/exclude parameters to be specified"));
                    }
                    let names = fields(v, false)?.into_iter().map(FieldName::from).collect();
                    selection = Some(Selection {
                        include: k == "include",
                        names,
                    });
                    explanation.insert(k.clone(), v.clone());
                }
                Some("computedMetaProjFields") => computed = fields(v, true)?,
                Some("eventFilter") => {
                    let f = v.as_document().ok_or_else(|| {
                        location!(7026902, "eventFilter field must be an object, got: {ty}")
                    })?;
                    event = Some(Query::parse_unoptimized(f, ctx)?);
                }
                Some("wholeBucketFilter") => {
                    let f = v.as_document().ok_or_else(|| {
                        location!(
                            7026903,
                            "wholeBucketFilter field must be an object, got: {ty}"
                        )
                    })?;
                    whole = Some(Query::parse_unoptimized(f, ctx)?);
                }
                Some("assumeNoMixedSchemaData") => flag!(6067202, "assumeClean"),
                Some("usesExtendedRange") => flag!(6646901, "usesExtendedRange"),
                Some("includeMinTimeAsMetadata") => flag!(6460208, "includeMinTimeAsMetadata"),
                Some("includeMaxTimeAsMetadata") => flag!(6460209, "includeMaxTimeAsMetadata"),
                Some("fixedBuckets") => flag!(7823300, "fixedBuckets"),
                Some("sbeCompatible") => flag!(8796100, "sbeCompatible"),
                _ => {
                    return Err(location!(
                        5346506,
                        "unrecognized parameter to $_internalUnpackBucket: {k}"
                    ))
                }
            }
        }
        let time = time.ok_or_else(|| {
            location!(
                5346508,
                "The $_internalUnpackBucket stage requires a timeField parameter"
            )
        })?;
        let span = span.ok_or_else(|| {
            location!(
                5510602,
                "The $_internalUnpackBucket stage requires a bucketMaxSpanSeconds parameter"
            )
        })?;
        if selection.is_none() {
            explanation.insert("exclude", Bson::Array(Vec::new()));
        }
        explanation.insert("timeField", &time);
        if let Some(meta) = &meta {
            explanation.insert("metaField", meta);
        }
        explanation.insert(SPAN, span);
        for field in [
            "assumeNoMixedSchemaData",
            "computedMetaProjFields",
            "eventFilter",
            "wholeBucketFilter",
            "usesExtendedRange",
            "fixedBuckets",
        ] {
            if let Some(v) = spec.get(field) {
                if v == &Bson::Boolean(false) {
                    continue;
                }
                explanation.insert(field, v.clone());
            }
        }
        if !selection.as_ref().is_some_and(|s| s.include) {
            explanation.insert("sbeCompatible", false);
        }
        Ok(Self {
            time,
            meta,
            filter_span: (selection.is_none() && computed.is_empty() && event.is_none())
                .then_some(i64::from(span) * 1000),
            selection,
            computed,
            event,
            whole,
            explanation,
            pending: None,
            all: false,
        })
    }

    // An exhaustive projection provides the subset of columns to unpack.
    // A pre-existing event filter still needs the original measurements.
    pub(crate) fn project(&mut self, deps: crate::expression::Dependencies) {
        if deps.whole {
            return;
        }
        if self.event.is_some() {
            self.whole = None;
            self.explanation.remove("wholeBucketFilter");
            return;
        }
        if self.selection.as_ref().is_some_and(|s| !s.names.is_empty()) {
            return;
        }
        let fields = deps
            .paths
            .into_iter()
            .filter_map(|p| p.into_iter().next())
            .collect::<std::collections::BTreeSet<_>>();
        let list = fields.iter().cloned().map(Bson::from).collect::<Vec<_>>();
        self.selection = Some(Selection {
            include: true,
            names: fields.into_iter().collect(),
        });
        self.explanation.remove("exclude");
        self.explanation.remove("include");
        self.explanation.remove("sbeCompatible");
        let mut spec = doc! {"include":list};
        spec.extend(std::mem::take(&mut self.explanation));
        self.explanation = spec;
    }

    pub(crate) fn explain(&self) -> Result<Document> {
        let mut spec = self.explanation.clone();
        // Do not require an explain serialization on ordinary reads.
        // Preserve literal filters supplied to the raw unpack stage.
        if let Some(query) = self
            .event
            .as_ref()
            .filter(|_| !spec.contains_key("eventFilter"))
        {
            let compatible = spec.remove("sbeCompatible");
            if let Some(whole) = &self.whole {
                spec.insert("wholeBucketFilter", whole.explain_pipeline_match()?);
            }
            spec.insert("eventFilter", query.explain_pipeline_match()?);
            if let Some(flag) = compatible {
                spec.insert("sbeCompatible", flag);
            }
        }
        Ok(doc! {"$_internalUnpackBucket":spec})
    }

    pub(crate) fn physical_hint(&self, pattern: &Document) -> crate::hint::Hint {
        crate::hint::Hint::Index(Bson::Document(super::index::physical_key(
            self.meta.as_deref(),
            pattern,
        )))
    }

    fn filters(&self) -> Option<super::filter::Filter<'_>> {
        Some(super::filter::Filter {
            time: &self.time,
            meta: self.meta.as_deref(),
            span_ms: self.filter_span?,
            same_locale: crate::collation::matches_identifier(),
        })
    }

    pub(crate) fn unfiltered_time(&self) -> Option<&str> {
        self.filter_span.map(|_| self.time.as_str())
    }

    pub(crate) fn metadata_match(&self, query: &Query) -> Option<Query> {
        let expression = self.filters()?.metadata(&query.serialize_matcher().ok()?)?;
        Query::parse_partial(&expression).ok()
    }

    pub(crate) fn paired(&self) -> bool {
        self.filter_span.is_some()
            && self.explanation.get_bool("assumeNoMixedSchemaData") == Ok(true)
    }

    pub(crate) fn filter_events(&mut self, query: Query) -> Option<Query> {
        let matcher = query.serialize_matcher().ok();
        self.event = Some(query);
        let matcher = matcher?;
        self.whole = self
            .filters()?
            .whole(&matcher)
            .and_then(|predicate| Query::parse_partial(&predicate).ok());
        self.candidate(&matcher)
    }

    pub(crate) fn bucket_match(&self, query: &Query) -> Option<Query> {
        self.candidate(&query.serialize_matcher().ok()?)
    }

    fn candidate(&self, matcher: &Document) -> Option<Query> {
        let bounded = self.paired() && !self.explanation.contains_key("usesExtendedRange");
        let mut predicate = self.filters()?.read_candidate(matcher, bounded)?;
        predicate.optimize().ok()?;
        (!predicate.match_all()).then_some(predicate)
    }

    pub(crate) fn start(&mut self, value: Value) -> Result<Option<Value>> {
        let Bson::Document(doc) = value.materialize(MAX_RESULT_BYTES)? else {
            return Err(Error::bad_value("expected a time-series bucket document"));
        };
        self.all = match &self.whole {
            Some(q) => q.matches(&doc)?,
            None => false,
        };
        self.pending = Some(Rows::open(
            doc,
            &self.time,
            self.meta.as_deref(),
            self.selection.as_ref(),
            &self.computed,
        )?);
        self.next()
    }

    pub(crate) fn next(&mut self) -> Result<Option<Value>> {
        if let Some(rows) = &mut self.pending {
            while let Some(doc) = rows.next()? {
                if !self.all {
                    if let Some(q) = &self.event {
                        if !q.matches(&doc)? {
                            continue;
                        }
                    }
                }
                return Value::from_document(doc).map(Some);
            }
            self.clear();
        }
        Ok(None)
    }
    pub(crate) fn clear(&mut self) {
        self.pending = None;
    }
}

pub(crate) struct Rows {
    index: usize,
    count: usize,
    time: Option<(FieldName, Cells)>,
    meta: Option<(FieldName, Bson)>,
    fields: Vec<(FieldName, Cells)>,
    computed: Document,
}

enum Cells {
    Compressed(Box<Column>),
    Legacy(Document),
}

// A measurement index visits only the column it needs. Legacy slots can
// be sparse and compressed columns can contain explicit skips.
pub(crate) fn visit_column(value: &Bson, mut visit: impl FnMut(&Bson) -> Result<()>) -> Result<()> {
    match value {
        Bson::Document(slots) => {
            for item in slots.values() {
                crate::session_cache::check_interrupt()?;
                visit(item)?;
            }
        }
        Bson::Binary(data) => {
            let mut column = Column::new(data.clone())?;
            let mut count = 0;
            while !column.finished() {
                crate::session_cache::check_interrupt()?;
                count += 1;
                if count > 1_000_000 {
                    return Err(Error::bad_value(
                        "invalid compressed time-series bucket count",
                    ));
                }
                if let Some(item) = column.read()? {
                    visit(&item)?;
                }
            }
        }
        _ => (),
    }
    Ok(())
}

impl Cells {
    fn new(value: Bson, name: &FieldName, version: i32) -> Result<Self> {
        match (version, value) {
            (1, Bson::Document(doc)) => Ok(Self::Legacy(doc)),
            (1, _) => Err(location!(
                10065,
                "invalid parameter: expected an object ({name})"
            )),
            (_, Bson::Binary(data)) => Ok(Self::Compressed(Box::new(Column::new(data)?))),
            _ => Err(Error::bad_value(
                "expected a BSON Column in a compressed bucket",
            )),
        }
    }

    fn put(&mut self, name: &FieldName, index: usize, end: bool, out: &mut Document) -> Result<()> {
        let value = match self {
            Self::Legacy(doc) => doc.get(index.to_string()).cloned(),
            Self::Compressed(column) => {
                let value = column.read()?;
                if end && !column.finished() {
                    return Err(Error::bad_value(
                        "time-series bucket count disagrees with BSON Column length",
                    ));
                }
                value
            }
        };
        if let Some(v) = value {
            out.insert(name.clone(), v);
        }
        Ok(())
    }
}

fn empty(bucket: &Document) -> Result<Error> {
    let mut id = Vec::new();
    if let Some(v) = bucket.get("_id") {
        crate::bson_diagnostic::value(&mut id, v)?;
    }
    Ok(location!(
        5346509,
        "A bucket with _id _id: {} contains an empty data region",
        String::from_utf8_lossy(&id)
    ))
}

impl Rows {
    pub(crate) fn new(doc: Document, time: &str, meta: Option<&str>) -> Result<Self> {
        Self::open(doc, time, meta, None, &[])
    }

    fn open(
        mut doc: Document,
        time: &str,
        meta: Option<&str>,
        selection: Option<&Selection>,
        computed: &[String],
    ) -> Result<Self> {
        let mut projected = Document::new();
        let selected =
            |name: &FieldName| selection.is_none_or(|s| s.include == s.names.contains(name));
        let visible =
            |name: &FieldName| selected(name) && !computed.iter().any(|n| name == n.as_str());
        for name in computed {
            if selected(&FieldName::from(name.as_str())) {
                if let Some(value) = doc.get(name) {
                    projected.insert(name, value.clone());
                }
            }
        }
        let has_data = doc.contains_key("data");
        let Some(Bson::Document(mut data)) = doc.remove("data") else {
            let field = if has_data { "data" } else { "" };
            return Err(location!(
                10065,
                "invalid parameter: expected an object ({field})"
            ));
        };
        if data.is_empty() {
            return Err(empty(&doc)?);
        }
        let time_data=data.remove(time).ok_or_else(||location!(5346700,"The $_internalUnpackBucket stage requires the data region to have a timeField object"))?;
        let control = doc
            .get_document("control")
            .map_err(|_| location!(10065, "invalid parameter: expected an object ()"))?;
        let version = control.get_i32("version").map_err(|_| {
            location!(
                5857903,
                "The $_internalUnpackBucket stage requires 'control.version' field to be present"
            )
        })?;
        let time_name = FieldName::from(time);
        let count = match version {
            1 => time_data
                .as_document()
                .ok_or_else(|| location!(10065, "invalid parameter: expected an object ({time})"))?
                .len(),
            2 | 3 => control
                .get_i32("count")
                .ok()
                .filter(|n| (0..=1_000_000).contains(n))
                .ok_or_else(|| Error::bad_value("invalid compressed time-series bucket count"))?
                as usize,
            _ => return Err(location!(5857900, "Invalid bucket version")),
        };
        if count == 0 {
            return Err(empty(&doc)?);
        }
        let meta=match (meta,doc.remove("meta")){
            (None,Some(_))=>return Err(location!(5369601,"The $_internalUnpackBucket stage expects buckets to have missing metadata regions if the metaField parameter is not provided")),
            (Some(k),Some(v))=>Some((FieldName::from(k),v)).filter(|(k,_)|visible(k)),
            _=>None,
        };
        let time = if visible(&time_name) {
            let cells = Cells::new(time_data, &time_name, version)?;
            Some((time_name, cells))
        } else {
            None
        };
        let mut fields = Vec::new();
        for (name, v) in data {
            if visible(&name) {
                let values = Cells::new(v, &name, version)?;
                fields.push((name, values));
            }
        }
        Ok(Self {
            index: 0,
            count,
            time,
            meta,
            fields,
            computed: projected,
        })
    }

    pub(crate) fn next(&mut self) -> Result<Option<Document>> {
        if self.index == self.count {
            return Ok(None);
        }
        if self.index.is_multiple_of(128) {
            crate::session_cache::check_interrupt()?;
        }
        let mut row = Document::new();
        let end = self.index + 1 == self.count;
        if let Some((name, cells)) = &mut self.time {
            cells.put(name, self.index, end, &mut row)?;
        }
        if let Some((name, v)) = &self.meta {
            row.insert(name.clone(), v.clone());
        }
        for (name, cells) in &mut self.fields {
            cells.put(name, self.index, end, &mut row)?;
        }
        for (name, v) in &self.computed {
            row.insert(name.clone(), v.clone());
        }
        self.index += 1;
        Ok(Some(row))
    }
}
