//! Common shard key parsing for placement and index validation.
use super::*;
use crate::ddl_request::wrong_types;

pub(crate) struct Refine<'a> {
    pub ns: &'a str,
    pub key: &'a Document,
    pub enforce: bool,
}

impl<'a> Refine<'a> {
    pub fn parse(cmd: &'a Document) -> Result<Self> {
        let name = "refineCollectionShardKey";
        let key = cmd
            .get("key")
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
            .ok_or_else(|| missing("refineCollectionShardKey.key"))?;
        Ok(Self {
            key: key
                .as_document()
                .ok_or_else(|| wrong_type("refineCollectionShardKey.key", key, "object"))?,
            ns: string(cmd, name, name)?,
            enforce: flag(cmd, "enforceUniquenessCheck", true)?,
        })
    }
}

pub(crate) struct ShardCollection<'a> {
    pub ns: &'a str,
    pub key: &'a Document,
    pub unique: bool,
    pub enforce: bool,
    pub create: bool,
    pub simple: bool,
    pub presplit: bool,
    pub series: Option<crate::timeseries::Series>,
}

fn flag(command: &Document, key: &str, default: bool) -> Result<bool> {
    match command.get(key) {
        None | Some(Bson::Null | Bson::Undefined) => Ok(default),
        Some(Bson::Boolean(value)) => Ok(*value),
        Some(value) if matches!(key, "implicitlyCreateIndex" | "enforceUniquenessCheck") => {
            Err(Error::new(
                14,
                "TypeMismatch",
                format!(
                    "Field '{key}' should be a boolean value, but found: {}",
                    crate::command::bson_type_name(value)
                ),
            ))
        }
        Some(value) => Err(wrong_type(&format!(".{key}"), value, "bool")),
    }
}

pub(crate) fn format_key(key: &Document) -> Result<String> {
    let mut out = Vec::new();
    crate::bson_diagnostic::document(&mut out, key)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub(crate) fn validate_key(key: &Document) -> Result<()> {
    if key.is_empty() {
        return Err(Error::bad_value("Shard key is empty"));
    }
    let mut hashed = false;
    for (field, value) in key {
        let path = field
            .as_str()
            .ok_or_else(|| Error::bad_value("invalid shard key field"))?;
        if path.is_empty() {
            return Err(Error::bad_value("Field  is empty"));
        }
        if path.split('.').any(str::is_empty) {
            return Err(Error::bad_value(format!(
                "Field {path} contains empty parts"
            )));
        }
        if path.split('.').any(|part| part.starts_with('$')) {
            return Err(Error::bad_value(format!(
                "Field {path} contains parts that start with '$'"
            )));
        }
        if value.as_str() == Some("hashed") {
            if hashed {
                return Err(Error::bad_value(format!("Shard key {} can contain at most one 'hashed' field. Failed to parse field {path}",format_key(key)?)));
            }
            hashed = true;
        } else if crate::key::numeric_integer(value)? != Some(1) {
            return Err(Error::bad_value(format!("Shard key {}numerical fields must be set to a value of 1 (ascending). Failed to parse field {path}",format_key(key)?)));
        }
    }
    Ok(())
}

pub(crate) fn namespace(value: &Bson) -> Result<&str> {
    let ns = value.as_str().ok_or_else(|| {
        Error::bad_value(format!(
            "collection name has invalid type {}",
            crate::command::bson_type_name(value)
        ))
    })?;
    let (db, coll) = ns
        .split_once('.')
        .filter(|(d, c)| !d.is_empty() && !c.is_empty())
        .ok_or_else(|| {
            Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid namespace specified '{ns}'"),
            )
        })?;
    crate::request_metadata::database_name(db.as_bytes())?;
    if coll.contains('$') || coll.contains('\0') || coll.starts_with('.') {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Invalid collection name: {coll}"),
        ));
    }
    Ok(ns)
}

impl<'a> ShardCollection<'a> {
    pub(crate) fn parse(cmd: &'a Document, key: &str) -> Result<Self> {
        let ns = namespace(cmd.get(key).ok_or_else(|| missing(key))?)?;
        let field = cmd
            .get("key")
            .filter(|f| !matches!(f, Bson::Null | Bson::Undefined))
            .ok_or_else(|| missing(".key"))?;
        let pattern = field
            .as_document()
            .ok_or_else(|| wrong_type(".key", field, "object"))?;
        let unique = flag(cmd, "unique", false)?;
        let create = flag(cmd, "implicitlyCreateIndex", true)?;
        let enforce = flag(cmd, "enforceUniquenessCheck", true)?;
        let presplit = flag(cmd, "presplitHashedZones", false)?;
        if let Some(v) = cmd
            .get("numInitialChunks")
            .filter(|f| !matches!(f, Bson::Null | Bson::Undefined))
        {
            if !matches!(
                v,
                Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
            ) {
                return Err(wrong_types(
                    ".numInitialChunks",
                    v,
                    "decimal, double, int, long",
                ));
            }
        }
        let collation = cmd
            .get("collation")
            .filter(|f| !matches!(f, Bson::Null | Bson::Undefined));
        if let Some(value) = collation {
            let doc = value
                .as_document()
                .ok_or_else(|| wrong_type(".collation", value, "object"))?;
            if crate::collation::Collation::parse(doc)?.spec().is_some() {
                return Err(Error::bad_value(format!(
                    "The collation for shardCollection must be {{locale: 'simple'}}, but found: {}",
                    format_key(doc)?
                )));
            }
        }
        let series = cmd
            .get("timeseries")
            .filter(|f| !matches!(f, Bson::Null | Bson::Undefined))
            .map(|v| crate::timeseries::Specification::parse(v, ".timeseries")?.resolve(None))
            .transpose()?;
        validate_key(pattern)?;
        if unique && hashed(pattern) {
            return Err(Error::new(72,"InvalidOptions","Hashed shard keys cannot be declared unique. It's possible to ensure uniqueness on the hashed field by declaring an additional (non-hashed) unique index on the field."));
        }
        Ok(Self {
            ns,
            key: pattern,
            unique,
            create,
            enforce,
            simple: collation.is_some(),
            presplit,
            series,
        })
    }

    pub(crate) fn index(&self, series: Option<&crate::timeseries::Series>) -> Result<Document> {
        let name = self
            .key
            .iter()
            .map(|(k, v)| {
                format!(
                    "{k}_{}",
                    if v.as_str() == Some("hashed") {
                        "hashed"
                    } else {
                        "1"
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("_");
        let mut spec = doc! {"key":self.key,"name":name};
        if let Some(series) = series {
            spec.insert(
                "key",
                crate::timeseries::index::physical_key(series.meta.as_deref(), self.key),
            );
        }
        if self.unique {
            spec.insert("unique", true);
        }
        crate::index_spec::normalize(&spec)
    }

    pub(crate) fn bucket_key(&self, series: &crate::timeseries::Series) -> Result<Document> {
        let mut key = Document::new();
        for (i, (field, kind)) in self.key.iter().enumerate() {
            if let Some(path) = crate::timeseries::index::meta_path(series.meta.as_deref(), field) {
                key.insert(path, kind);
            } else if field.as_str() == Some(series.time.as_str()) {
                if i + 1 != self.key.len() {
                    return Err(Error::new(5914000,"Location5914000",format!("the time field '{field}' can be only at the end of the shard key pattern")));
                }
                if kind.as_str() == Some("hashed") {
                    return Err(Error::new(880031,"Location880031",format!("Invalid shard key for time-series collection: {}. Shard keys on the time field must be ascending or descending (numbers only).",format_key(self.key)?)));
                }
                key.insert(format!("control.min.{field}"), kind);
            } else {
                return Err(Error::new(
                    5914001,
                    "Location5914001",
                    "only the time field or meta field can be part of shard key pattern",
                ));
            }
        }
        Ok(key)
    }
}

pub(crate) fn hashed(key: &Document) -> bool {
    key.values().any(|v| v.as_str() == Some("hashed"))
}

pub(crate) fn bound(key: &Document, v: Bson) -> Document {
    key.keys().map(|name| (name.clone(), v.clone())).collect()
}
