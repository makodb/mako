//! Parse the destination once per authorization or execution check. Both
//! checks must resolve the same namespace, even for explicit cross-db writes.
use super::{Error, Result};
use bson::{doc, Bson, Document};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Replace,
    Merge,
    Reduce,
}

#[derive(Clone, Copy)]
pub(crate) enum Output<'a> {
    Inline,
    Collection {
        db: &'a str,
        coll: &'a str,
        mode: Mode,
        explicit: bool,
        sharded: bool,
    },
}

fn flag(spec: &Document, key: &str) -> Result<bool> {
    match spec.get(key) {
        None => Ok(false),
        Some(Bson::Boolean(true)) => Ok(true),
        Some(Bson::Boolean(false)) => {
            Err(Error::bad_value(format!("{key} field value must be true")))
        }
        _ => Err(Error::bad_value(format!(
            "{key} field value must be boolean"
        ))),
    }
}

impl<'a> Output<'a> {
    pub(crate) fn parse(out: &'a Bson, default_db: &'a str) -> Result<Self> {
        let (db, coll, mode, explicit, sharded) = match out {
            Bson::String(coll) => (default_db, coll.as_str(), Mode::Replace, false, false),
            Bson::Document(spec) => {
                if let Some(v) = spec.get("inline") {
                    if spec.len() != 1 {
                        return Err(Error::new(
                            72,
                            "InvalidOptions",
                            "'inline' must be specified alone",
                        ));
                    }
                    if crate::compare::rank(v) != 10
                        || !crate::key::compare_numbers(v, &Bson::Int32(1))?.is_eq()
                    {
                        return Err(Error::bad_value("'inline' takes only numeric '1'"));
                    }
                    return Ok(Self::Inline);
                }
                let (key, mode) = [
                    ("replace", Mode::Replace),
                    ("merge", Mode::Merge),
                    ("reduce", Mode::Reduce),
                ]
                .into_iter()
                .find(|(key, _)| spec.contains_key(*key))
                .ok_or_else(|| Error::bad_value("'out' requires 'replace', 'merge' or 'reduce'"))?;
                let coll = spec.get_str(key).map_err(|_| {
                    Error::bad_value(format!(
                        "'{key}' supports only string consisting of output collection name"
                    ))
                })?;
                let sharded = flag(spec, "sharded")?;
                flag(spec, "nonAtomic")?;
                let db = match spec.get("db") {
                    None => default_db,
                    Some(Bson::String(s)) => s.as_str(),
                    _ => return Err(Error::bad_value("db field value must be string")),
                };
                if spec.keys().any(|k| {
                    k != key && !matches!(k.as_str(), Some("sharded" | "db" | "nonAtomic"))
                }) {
                    return Err(Error::bad_value("'out' supports only output type with collection name, optional 'sharded' and optional 'db'"));
                }
                (db, coll, mode, spec.contains_key("db"), sharded)
            }
            _ => {
                return Err(Error::bad_value(
                    "'out' must be either a string or an object",
                ))
            }
        };
        if coll.is_empty() || db.is_empty() || db.contains(['.', ' ', '/', '\\', '"', '\0']) {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid output namespace {db} for MapReduce"),
            ));
        }
        crate::request_metadata::database_name(db.as_bytes())?;
        crate::collection_stats::validate_namespace(db, coll)?;
        if matches!(db, "admin" | "local" | "config") {
            return Err(if explicit {
                Error::new(
                    115,
                    "CommandNotSupported",
                    "cannot target internal database as output",
                )
            } else {
                Error::new(
                    31321,
                    "Location31321",
                    format!("Can't output mapReduce results to internal DB {db}"),
                )
            });
        }
        if coll.starts_with("system.") {
            let (code, name) = if mode == Mode::Replace {
                (17385, "Location17385")
            } else {
                (31319, "Location31319")
            };
            return Err(Error::new(
                code,
                name,
                format!("Can't output mapReduce results to special collection {coll}"),
            ));
        }
        Ok(Self::Collection {
            db,
            coll,
            mode,
            explicit,
            sharded,
        })
    }

    pub(super) fn append(
        self,
        stages: &mut Vec<Bson>,
        reduce: &str,
        finalize: Option<&Bson>,
    ) -> Result<()> {
        let Self::Collection {
            db,
            coll,
            mode,
            sharded,
            ..
        } = self
        else {
            return Ok(());
        };
        if sharded {
            let message = if mode == Mode::Replace {
                "Combination of 'out.sharded' and 'replace' output mode is not supported. Cannot replace an existing sharded collection or create a new sharded collection. Please create the sharded collection first and use a different output mode or consider using an unsharded collection."
            } else {
                "Cannot use mapReduce to create a new sharded collection. Please create and shard the target collection before proceeding."
            };
            return Err(Error::new(72, "InvalidOptions", message));
        }
        let into = doc! {"db":db,"coll":coll};
        if mode == Mode::Replace {
            stages.push(doc! {"$out":into}.into());
        } else {
            let matched = if mode == Mode::Merge {
                Bson::String("replace".into())
            } else {
                // The incoming value is already finalized. Combine it with
                // the target value and finalize the combined value again.
                let mut steps = vec![Bson::Document(
                    doc! {"$project":{"_id":true,"value":{"$function":{
                        "body":reduce,"args":["$_id",["$value","$$new.value"]],"lang":"js"
                    }}}},
                )];
                steps.extend(finalize.cloned());
                Bson::Array(steps)
            };
            // Implicit _id matching uses the target's default even when the
            // map stage groups its input with a different collation.
            stages.push(
                doc! {"$merge":{"into":into,"whenMatched":matched,"whenNotMatched":"insert"}}
                    .into(),
            );
        }
        Ok(())
    }

    pub(super) fn write_response(self) -> Document {
        match self {
            Self::Inline => unreachable!("inline mapReduce has no write target"),
            Self::Collection {
                db,
                coll,
                explicit: true,
                ..
            } => doc! {"result":{"db":db,"collection":coll},"ok":1.0},
            Self::Collection { coll, .. } => doc! {"result":coll,"ok":1.0},
        }
    }
}
