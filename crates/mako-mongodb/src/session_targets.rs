//! Session selectors for listing and interruption. A pattern's users and roles
//! describe the requesting identity. Only uid and lsid restrict its targets.
use crate::{
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    session::{binary, Id},
};
use bson::{spec::BinarySubtype, Bson, Document};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Targets {
    all: bool,
    users: BTreeSet<[u8; 32]>,
    sessions: BTreeSet<Id>,
}

pub(crate) fn documents(
    value: &Bson,
    path: &str,
    mut visit: impl FnMut(&Document) -> Result<()>,
) -> Result<()> {
    let array = value
        .as_array()
        .ok_or_else(|| wrong_type(path, value, "array"))?;
    for (index, item) in array.iter().enumerate() {
        if matches!(item, Bson::Null | Bson::Undefined) {
            continue;
        }
        let doc = item
            .as_document()
            .ok_or_else(|| wrong_type(&format!("{path}.{index}"), item, "object"))?;
        visit(doc)?;
    }
    Ok(())
}

fn identity<'a>(doc: &'a Document, path: &str, field: &str) -> Result<(&'a [u8], &'a [u8])> {
    let mut database = None;
    let mut name = None;
    for (key, value) in doc {
        let slot = if key == "db" {
            &mut database
        } else if key == field {
            &mut name
        } else {
            return Err(unknown(path, key));
        };
        if !matches!(value, Bson::Null | Bson::Undefined) {
            *slot = Some(
                value
                    .as_string_bytes()
                    .ok_or_else(|| wrong_type(&format!("{path}.{key}"), value, "string"))?,
            );
        }
    }
    let db = database.ok_or_else(|| missing(&format!("{path}.db")))?;
    let name = name.ok_or_else(|| missing(&format!("{path}.{field}")))?;
    Ok((name, db))
}

pub(crate) fn user_uid(entry: &Document, path: &str) -> Result<[u8; 32]> {
    let (user, db) = identity(entry, path, "user")?;
    let mut digest = Sha256::new();
    if !user.is_empty() || !db.is_empty() {
        digest.update(user);
        digest.update(b"@");
        digest.update(db);
    }
    Ok(digest.finalize().into())
}

impl Targets {
    pub fn parse(name: &str, value: Option<&Bson>) -> Result<Self> {
        let path = if name == "killAllSessions" {
            "KillAllSessionsCmd.killAllSessions"
        } else {
            "KillAllSessionsByPatternCmd.killAllSessionsByPattern"
        };
        let value = value
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
            .ok_or_else(|| missing(path))?;
        let mut target = Self::default();
        documents(value, path, |entry| {
            if name == "killAllSessions" {
                target.users.insert(user_uid(entry, path)?);
                Ok(())
            } else {
                target.add_pattern(entry, path)
            }
        })?;
        target.all |= target.users.is_empty() && target.sessions.is_empty();
        Ok(target)
    }

    fn add_pattern(&mut self, entry: &Document, path: &str) -> Result<()> {
        let mut uid = None;
        let mut session = None;
        for (key, value) in entry {
            let prefix = format!("{path}.{key}");
            match key.as_str() {
                Some("uid" | "lsid" | "users" | "roles")
                    if matches!(value, Bson::Null | Bson::Undefined) => {}
                Some("uid") => {
                    let bytes = binary(&prefix, value, BinarySubtype::Generic)?;
                    uid = Some(bytes.try_into().map_err(|_| {
                        Error::new(
                            12,
                            "UnsupportedFormat",
                            format!("Unsupported SHA256Block hash length: {}", bytes.len()),
                        )
                    })?);
                }
                Some("lsid") => {
                    // A UUID-only selector inherits the current owner. Keep
                    // the full identifier so another owner's UUID cannot match.
                    let id = Id::parse_at(value, &prefix)?;
                    if value
                        .as_document()
                        .and_then(|d| d.get("uid"))
                        .is_some_and(|v| matches!(v, Bson::Null | Bson::Undefined))
                    {
                        return Err(missing(&format!("{prefix}.uid")));
                    }
                    if id.is_child() {
                        return Err(Error::new(
                            72,
                            "InvalidOptions",
                            "Cannot kill a child session",
                        ));
                    }
                    session = Some(id);
                }
                Some("users" | "roles") => {
                    let field = if key == "users" { "user" } else { "role" };
                    documents(value, &prefix, |doc| {
                        identity(doc, &prefix, field).map(|_| ())
                    })?;
                }
                _ => return Err(unknown(path, key)),
            }
        }
        if let Some(uid) = uid {
            self.users.insert(uid);
        } else if let Some(id) = session {
            self.sessions.insert(id);
        } else {
            self.all = true;
        }
        Ok(())
    }

    pub fn matches(&self, id: &Id) -> bool {
        self.all || self.users.contains(id.uid()) || self.sessions.contains(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, Binary};

    #[test]
    fn uuid_only_pattern_keeps_the_owner_boundary() {
        let uuid = Binary {
            subtype: BinarySubtype::Uuid,
            bytes: vec![1; 16],
        };
        let owner = Binary {
            subtype: BinarySubtype::Generic,
            bytes: vec![2; 32],
        };
        let pattern = Bson::Array(vec![Bson::Document(doc! {"lsid":{"id":&uuid}})]);
        let targets = Targets::parse("killAllSessionsByPattern", Some(&pattern)).unwrap();
        let own = Id::parse_at(&Bson::Document(doc! {"id":&uuid}), "lsid").unwrap();
        let foreign = Id::parse_at(&Bson::Document(doc! {"id":&uuid,"uid":owner}), "lsid").unwrap();
        assert!(targets.matches(&own));
        assert!(!targets.matches(&foreign));
        assert!(!targets.matches(&Id::new()));
    }
}
