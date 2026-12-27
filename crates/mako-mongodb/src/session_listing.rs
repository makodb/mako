//! Local listings fix the eligible IDs at cursor creation, then look up
//! activity on demand. Stored listings read the ordinary sessions collection.
use crate::{
    command::bson_type_name,
    ddl_request::{unknown, wrong_type},
    error::{Error, Result},
    expression_value::Value,
    session::Id,
    session_cache::{check_interrupt, Cache},
    session_targets::{documents, user_uid},
};
use bson::{doc, spec::BinarySubtype, Binary, Bson};
use std::{borrow::Cow, collections::BTreeSet, sync::Arc};

const LOCAL: &str = "$listLocalSessions";
const STORED: &str = "$listSessions";

#[derive(Default)]
pub(crate) struct Users {
    all: bool,
    uids: BTreeSet<[u8; 32]>,
}

impl Users {
    fn parse(name: &str, operand: &Bson) -> Result<Self> {
        let options = operand.as_document().ok_or_else(|| {
            Error::new(
                14,
                "TypeMismatch",
                format!(
                    "{name} options must be specified in an object, but found: {}",
                    bson_type_name(operand)
                ),
            )
        })?;
        let mut users = Self::default();
        for (key, value) in options {
            let path = format!("{name}.{key}");
            match key.as_str() {
                Some("allUsers" | "users") if matches!(value, Bson::Null | Bson::Undefined) => {}
                Some("allUsers") => {
                    users.all = value
                        .as_bool()
                        .ok_or_else(|| wrong_type(&path, value, "bool"))?;
                }
                Some("users") => documents(value, &path, |entry| {
                    users.uids.insert(user_uid(entry, &path)?);
                    Ok(())
                })?,
                _ => return Err(unknown(name, key)),
            }
        }
        if users.all && !users.uids.is_empty() {
            return Err(Error::new(
                12,
                "UnsupportedFormat",
                format!(
                    "{name} may not specify {{allUsers:true}} and {{users:[...]}} at the same time"
                ),
            ));
        }
        if !users.all && users.uids.is_empty() {
            users.uids.insert(crate::authorization::access::uid());
        }
        if (users.all
            || users
                .uids
                .iter()
                .any(|uid| !crate::authorization::access::own_session(uid)))
            && !crate::authorization::access::can_list_sessions()
        {
            return Err(crate::authorization::access::denied(
                "Not authorized to list other users' sessions",
            ));
        }
        Ok(users)
    }

    pub fn open(self, cache: &Arc<Cache>) -> Result<Local> {
        let ids = cache.recent_ids(|id| self.all || self.uids.contains(id.uid()))?;
        Ok(Local {
            cache: Arc::clone(cache),
            ids: ids.into_iter(),
        })
    }
}

pub(crate) fn authorized(original: &bson::Document) -> bool {
    let Some(first) = original
        .get_array("pipeline")
        .ok()
        .and_then(|p| p.first())
        .and_then(Bson::as_document)
    else {
        return true;
    };
    for name in [LOCAL, STORED] {
        if let Some(value) = first.get(name) {
            return Users::parse(name, value).is_ok();
        }
    }
    true
}

pub(crate) struct Local {
    cache: Arc<Cache>,
    ids: std::vec::IntoIter<Id>,
}

impl Local {
    pub fn next(&mut self) -> Result<Option<Value>> {
        for id in self.ids.by_ref() {
            check_interrupt()?;
            if let Some((last_use, user)) = self.cache.activity(&id)? {
                let mut doc = doc! {"_id": id.to_document(), "lastUse": last_use};
                if let Some(user) = user {
                    doc.insert("user", user);
                }
                return Value::from_document(doc).map(Some);
            }
        }
        Ok(None)
    }
}

/// The envelope check guarantees one field per stage. Preserve the collection
/// cursor for $listSessions so getMore, invalidation and indexes work as usual.
pub(crate) fn split<'a>(
    values: &'a [Bson],
    database: &str,
    collection: Option<&str>,
    strict: bool,
) -> Result<(Option<Users>, Cow<'a, [Bson]>)> {
    let mut listing = None;
    for (index, stage) in values.iter().enumerate() {
        let (key, operand) = stage.as_document().unwrap().iter().next().unwrap();
        let Some(name @ (LOCAL | STORED)) = key.as_str() else {
            continue;
        };
        let users = Users::parse(name, operand)?;
        if name == LOCAL && collection.is_some() {
            return Err(Error::new(73, "InvalidNamespace",
                "$listLocalSessions must be run against the database with {aggregate: 1}, not a collection"));
        }
        if name == STORED && (database != "config" || collection != Some("system.sessions")) {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                "$listSessions may only be run against config.system.sessions",
            ));
        }
        if strict {
            return Err(Error::new(
                323,
                "APIStrictError",
                format!("{name} is not allowed with 'apiStrict: true' in API Version 1"),
            ));
        }
        if index != 0 {
            if collection.is_none() && listing.is_none() {
                let first = values[0].as_document().unwrap().keys().next().unwrap();
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!(
                        "{{aggregate: 1}} is not valid for '{first}'; a collection is required."
                    ),
                ));
            }
            return Err(Error::new(
                40602,
                "Location40602",
                format!("{name} is only valid as the first stage in a pipeline"),
            ));
        }
        listing = Some((name, users));
    }

    match listing {
        None => Ok((None, Cow::Borrowed(values))),
        Some((LOCAL, users)) => Ok((Some(users), Cow::Borrowed(&values[1..]))),
        Some((_, users)) if users.all => Ok((None, Cow::Borrowed(&values[1..]))),
        Some((_, users)) => {
            let uids = users
                .uids
                .into_iter()
                .map(|bytes| {
                    Bson::Binary(Binary {
                        subtype: BinarySubtype::Generic,
                        bytes: bytes.to_vec(),
                    })
                })
                .collect::<Vec<_>>();
            let mut pipeline = Vec::with_capacity(values.len());
            pipeline.push(Bson::Document(doc! {"$match": {"_id.uid": {"$in": uids}}}));
            pipeline.extend_from_slice(&values[1..]);
            Ok((None, Cow::Owned(pipeline)))
        }
    }
}
