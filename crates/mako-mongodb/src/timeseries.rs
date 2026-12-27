//! Canonical time-series options shared by the bucket catalog and its logical view.
use crate::{
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    index_modify::invalid,
};
use bson::{doc, Bson, Document};

pub(crate) mod bucket;
mod column;
pub(crate) mod create;
mod filter;
pub(crate) mod index;
pub(crate) mod unpack;
pub(crate) mod write;

pub(crate) const PREFIX: &str = "system.buckets.";
const SPAN: &str = "bucketMaxSpanSeconds";
const ROUND: &str = "bucketRoundingSeconds";
const GRANULARITY: &str = "granularity";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Window {
    Seconds,
    Minutes,
    Hours,
    Custom(i32),
}

impl Window {
    pub(crate) fn rounding(self) -> i32 {
        match self {
            Self::Seconds => 60,
            Self::Minutes => 3600,
            Self::Hours => 86400,
            Self::Custom(seconds) => seconds,
        }
    }

    pub(crate) fn span(self) -> i32 {
        match self {
            Self::Seconds => 3600,
            Self::Minutes => 86400,
            Self::Hours => 2592000,
            Self::Custom(seconds) => seconds,
        }
    }

    fn write(self, output: &mut Document) {
        match self {
            Self::Seconds => output.insert(GRANULARITY, "seconds"),
            Self::Minutes => output.insert(GRANULARITY, "minutes"),
            Self::Hours => output.insert(GRANULARITY, "hours"),
            Self::Custom(seconds) => output.insert(ROUND, seconds),
        };
        output.insert(SPAN, self.span());
    }
}

#[derive(Clone, Default)]
pub(crate) struct WindowOptions {
    granularity: Option<Window>,
    span: Option<i32>,
    round: Option<i32>,
}

impl WindowOptions {
    pub(crate) fn parse_change(value: &Bson, strict: bool) -> Result<Self> {
        let path = "collMod.timeseries";
        let mut options = Self::default();
        for (key, value) in value
            .as_document()
            .ok_or_else(|| wrong_type(path, value, "object"))?
        {
            options.field(path, key, value, strict)?;
        }
        Ok(options)
    }

    pub(crate) fn transition(&self, old: Window) -> Result<Window> {
        let new = if let Some(unit) = self.granularity {
            if self.span.is_some_and(|span| span != unit.span()) {
                return Err(invalid("Timeseries 'bucketMaxSpanSeconds' is not configurable to a value other than the default for the provided granularity"));
            }
            if self.round.is_some() {
                return Err(invalid("Timeseries 'bucketRoundingSeconds' is not configurable alongside the granularity parameter"));
            }
            if !matches!(old, Window::Custom(_)) && unit.span() < old.span() {
                return Err(invalid("Invalid transition for timeseries.granularity. Can only transition from 'seconds' to 'minutes' or 'minutes' to 'hours'."));
            }
            unit
        } else {
            match (self.span, self.round) {
                (None, None) => return Ok(old),
                (Some(span), Some(round)) if span == round => Window::Custom(span),
                (Some(_), Some(_)) => return Err(invalid("Timeseries 'bucketRoundingSeconds' needs to be equal to 'bucketMaxSpanSeconds'")),
                _ => return Err(invalid("Timeseries 'bucketMaxSpanSeconds' and 'bucketRoundingSeconds' need to be set alongside each other")),
            }
        };
        if new.span() < old.span() {
            return Err(invalid(
                "Timeseries 'bucketMaxSpanSeconds' needs to be equal or greater to transition",
            ));
        }
        if new.rounding() < old.rounding() {
            return Err(invalid(
                "Timeseries 'bucketRoundingSeconds' needs to be equal or greater to transition",
            ));
        }
        Ok(new)
    }

    fn field(
        &mut self,
        path: &str,
        key: &bson::FieldName,
        value: &Bson,
        strict: bool,
    ) -> Result<()> {
        let Some(field @ (SPAN | ROUND | GRANULARITY)) = key.as_str() else {
            return Err(unknown(path, key));
        };
        if matches!(value, Bson::Null | Bson::Undefined) {
            return Ok(());
        }
        let name = format!("{path}.{field}");
        if field == GRANULARITY {
            self.granularity = Some(
                match value
                    .as_str()
                    .ok_or_else(|| wrong_type(&name, value, "string"))?
                {
                    "seconds" => Window::Seconds,
                    "minutes" => Window::Minutes,
                    "hours" => Window::Hours,
                    text => {
                        return Err(Error::bad_value(format!(
                            "Enumeration value '{text}' for field '{name}' is not a valid value."
                        )))
                    }
                },
            );
            return Ok(());
        }
        let n = crate::key::numeric_i32(value)?
            .ok_or_else(|| wrong_types(&name, value, "double, int, long, decimal"))?;
        if strict {
            return Err(Error::new(
                323,
                "APIStrictError",
                format!("BSON field '{name}' is not allowed with apiStrict:true."),
            ));
        }
        if !(1..=31_536_000).contains(&n) {
            let limit = if n < 1 { ">= 1" } else { "<= 31536000" };
            return Err(Error::bad_value(format!(
                "BSON field '{field}' value must be {limit}, actual value '{n}'"
            )));
        }
        if field == SPAN {
            self.span = Some(n);
        } else {
            self.round = Some(n);
        }
        Ok(())
    }

    fn resolve(&self) -> Result<Window> {
        if let Some(granularity) = self.granularity {
            if self.span.is_some_and(|span| span != granularity.span()) {
                return Err(invalid(format!("Time-series 'bucketMaxSpanSeconds' cannot be set to a value other than the default of {} for the provided granularity", granularity.span())));
            }
            if self.round.is_some() {
                return Err(invalid("Time-series 'bucketRoundingSeconds' cannot be set alongside the granularity parameter"));
            }
            return Ok(granularity);
        }
        if self.span != self.round {
            return Err(invalid(
                "Time-series 'bucketRoundingSeconds' must be equal to 'bucketMaxSpanSeconds'",
            ));
        }
        Ok(self.span.map_or(Window::Seconds, Window::Custom))
    }
}

#[derive(Clone)]
pub(crate) struct Series {
    pub(crate) time: String,
    pub(crate) meta: Option<String>,
    pub(crate) window: Window,
}

/// IDL validation is eager. Output cursors defer window consistency checks
/// until the first request that actually writes the destination.
#[derive(Clone)]
pub(crate) struct Specification {
    time: String,
    meta: Option<String>,
    window: WindowOptions,
}

impl Specification {
    pub(crate) fn parse(value: &Bson, path: &str) -> Result<Self> {
        let doc = value
            .as_document()
            .ok_or_else(|| wrong_type(path, value, "object"))?;
        let mut time = None;
        let mut meta = None;
        let mut window = WindowOptions::default();
        for (key, value) in doc {
            match key.as_str() {
                Some(field @ ("timeField" | "metaField")) => {
                    if matches!(value, Bson::Null | Bson::Undefined) {
                        continue;
                    }
                    let name = value
                        .as_str()
                        .ok_or_else(|| wrong_type(&format!("{path}.{field}"), value, "string"))?;
                    if name.contains('\0') {
                        return Err(Error::bad_value(
                            "The 'timeField' or the 'metaField' cannot contain embedded null bytes",
                        ));
                    }
                    if field == "timeField" {
                        time = Some(name.to_owned());
                    } else {
                        meta = Some(name.to_owned());
                    }
                }
                _ => window.field(path, key, value, false)?,
            }
        }
        let time = time.ok_or_else(|| missing(&format!("{path}.timeField")))?;
        Ok(Self { time, meta, window })
    }

    pub(crate) fn describe(&self) -> Document {
        let mut options = doc! {"timeField": &self.time};
        if let Some(meta) = &self.meta {
            options.insert("metaField", meta);
        }
        if let Some(window) = self.window.granularity {
            window.write(&mut options);
            options.remove(SPAN);
        }
        if let Some(round) = self.window.round {
            options.insert(ROUND, round);
        }
        if let Some(span) = self.window.span {
            options.insert(SPAN, span);
        }
        options
    }

    fn matches(&self, current: &Series) -> bool {
        let (granularity, round) = match current.window {
            Window::Custom(n) => (None, Some(n)),
            window => (Some(window), None),
        };
        self.time == current.time
            && self.meta == current.meta
            && self.window.round == round
            && self.window.granularity.unwrap_or(Window::Seconds)
                == granularity.unwrap_or(Window::Seconds)
            && self
                .window
                .span
                .is_none_or(|span| span == current.window.span())
    }

    pub(crate) fn resolve(&self, current: Option<&Series>) -> Result<Series> {
        if let Some(destination) = current.filter(|series| !self.matches(series)) {
            let mut message = b"Time-series options inputted must match the existing time-series collection. Received: ".to_vec();
            crate::bson_diagnostic::document(&mut message, &self.describe())?;
            message.extend_from_slice(b"Found: timeseries: ");
            crate::bson_diagnostic::document(&mut message, &destination.options())?;
            return Err(Error::from_bytes(7406103, "Location7406103", message));
        }
        Ok(Series {
            time: self.time.clone(),
            meta: self.meta.clone(),
            window: self.window.resolve()?,
        })
    }
}

impl Series {
    pub(crate) fn parse(value: &Bson) -> Result<Self> {
        Specification::parse(value, "create.timeseries")?.resolve(None)
    }

    pub(crate) fn validate_names(&self, database: &str, collection: &str) -> Result<()> {
        if collection.starts_with("system.") && !is_bucket(collection) {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid system namespace: {database}.{collection}"),
            ));
        }
        for (field, name) in [
            ("timeField", Some(&self.time)),
            ("metaField", self.meta.as_ref()),
        ] {
            if name.is_some_and(|name| name.contains('.')) {
                return Err(invalid(format!("{database}.{collection}: '{field}' must be a top-level field and not contain a '.'")));
            }
        }
        if self.meta.as_deref() == Some("_id") {
            return Err(invalid("'metaField' cannot be \"_id\""));
        }
        if self.meta.as_ref() == Some(&self.time) {
            return Err(invalid("'metaField' cannot be the same as 'timeField'"));
        }
        Ok(())
    }

    fn fields(&self) -> Document {
        let mut doc = doc! {"timeField": &self.time};
        if let Some(meta) = &self.meta {
            doc.insert("metaField", meta);
        }
        doc
    }

    pub(crate) fn options(&self) -> Document {
        let mut fields = self.fields();
        self.window.write(&mut fields);
        fields
    }

    pub(crate) fn view(&self, name: &str, collation: Option<&Document>) -> crate::view::Definition {
        let mut unpack = self.fields();
        unpack.insert(SPAN, self.window.span());
        crate::view::Definition {
            name: name.into(),
            source: format!("{PREFIX}{name}"),
            pipeline: vec![Bson::Document(doc! {"$_internalUnpackBucket":unpack})],
            collation: collation.cloned(),
        }
    }

    pub(crate) fn validator(&self) -> Document {
        let mut properties = Document::new();
        properties.insert(&self.time, doc! {"bsonType":"date"});
        let bounds = doc! {"bsonType":"object","required":[&self.time],"properties":properties};
        doc! {"$jsonSchema":{
            "bsonType":"object",
            "required":["_id","control","data"],
            "properties":{
                "_id":{"bsonType":"objectId"},
                "control":{
                    "bsonType":"object",
                    "required":["version","min","max"],
                    "properties":{
                        "version":{"bsonType":"number"},
                        "min":&bounds,
                        "max":bounds,
                        "closed":{"bsonType":"bool"},
                        "count":{"bsonType":"number","minimum":1}
                    },
                    "additionalProperties":false
                },
                "data":{"bsonType":"object"},
                "meta":{}
            },
            "additionalProperties":false
        }}
    }

    pub(crate) fn default_index(&self) -> Result<Option<Document>> {
        let Some(meta) = &self.meta else {
            return Ok(None);
        };
        let mut logical = Document::new();
        logical.insert(meta, 1);
        logical.insert(&self.time, 1);
        let key = index::physical_key(Some(meta), &logical);
        let name = format!("{meta}_1_{}_1", self.time);
        let spec = doc! {"v":2, "name":name, "key":key};
        crate::index_spec::CommandSpec::parse(&spec)?
            .finish_catalog(false, None)
            .map(Some)
    }

    /// Only physical patterns with an equivalent measurement index are visible.
    pub(crate) fn logical_index(&self, mut spec: Document) -> Option<Document> {
        if let Some(Bson::Document(mut original)) = spec.remove("originalSpec") {
            if let Some(version) = spec.remove(crate::geo::index::VERSION) {
                original.insert(crate::geo::index::VERSION, version);
            }
            return Some(original);
        }
        let mut key = Document::new();
        let mut parts = spec.get_document("key").ok()?.iter();
        while let Some((field, dir)) = parts.next() {
            let field = field.as_str()?;
            if field == "meta" || field.starts_with("meta.") {
                key.insert(
                    format!("{}{}", self.meta.as_ref()?, &field[4..]),
                    dir.clone(),
                );
            } else if dir.as_str() == Some("2dsphere_bucket") {
                key.insert(field.strip_prefix("data.")?, "2dsphere");
            } else {
                let (first, second) = if crate::key::numeric_i32(dir).ok()?? == 1 {
                    ("control.min.", "control.max.")
                } else {
                    ("control.max.", "control.min.")
                };
                let path = field.strip_prefix(first)?;
                let (next, direction) = parts.next()?;
                if next.as_str()? != format!("{second}{path}") || dir != direction {
                    return None;
                }
                key.insert(path, dir.clone());
            }
        }
        spec.insert("key", key);
        Some(spec)
    }
}

pub(crate) fn is_bucket(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|logical| !logical.is_empty())
}

pub(crate) fn reserved() -> Error {
    Error::new(
        20,
        "IllegalOperation",
        "Creation of a timeseries bucket collection without timeseries options is not allowed",
    )
}
