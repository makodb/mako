//! Session selectors for listing and interruption. An empty outer list
//! selects all sessions. An unmatched owner or role selects none.
use crate::{
    authorization::Name,
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    session::{binary, Id},
    storage::{Store, Worker},
};
use bson::{spec::BinarySubtype, Bson, Document};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Targets {
    all: bool,
    implicit_owner: bool,
    users: BTreeSet<[u8; 32]>,
    roles: BTreeSet<Name>,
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
    pub(super) fn validate_command(&self) -> Result<()> {
        // The wire pattern uses a full LogicalSessionId. Internal selection
        // can resolve an implicit owner, but a command must supply it.
        if self.implicit_owner {
            return Err(missing(
                "KillAllSessionsByPatternCmd.killAllSessionsByPattern.lsid.uid",
            ));
        }
        Ok(())
    }

    pub fn parse(name: &str, value: Option<&Bson>) -> Result<Self> {
        let path = if name == "killAllSessions" {
            "KillAllSessionsCmd.killAllSessions"
        } else {
            "KillAllSessionsByPatternCmd.killAllSessionsByPattern"
        };
        let value = value
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
            .ok_or_else(|| missing(path))?;
        let mut target = Self {
            all: value.as_array().is_some_and(Vec::is_empty),
            ..Self::default()
        };
        documents(value, path, |entry| {
            if name == "killAllSessions" {
                target.users.insert(user_uid(entry, path)?);
                Ok(())
            } else {
                target.add_pattern(entry, path)
            }
        })?;
        Ok(target)
    }

    fn add_pattern(&mut self, entry: &Document, path: &str) -> Result<()> {
        if entry.contains_key("users") || entry.contains_key("roles") {
            // Do not give a compound owner pattern a wider scope by
            // treating its fields as independent alternatives.
            if entry.len() != 1 {
                return Err(Error::new(
                    72,
                    "InvalidOptions",
                    "Specify one owner selector per pattern",
                ));
            }
            // Null optional lists contribute no selected owners. Only an
            // empty outer list selects all sessions.
            if matches!(
                entry.get("users").or_else(|| entry.get("roles")),
                Some(Bson::Null | Bson::Undefined)
            ) {
                return Ok(());
            }
            if let Some(value) = entry.get("users") {
                let path = format!("{path}.users");
                return documents(value, &path, |doc| {
                    self.users.insert(user_uid(doc, &path)?);
                    Ok(())
                });
            }
            let path = format!("{path}.roles");
            let value = entry.get("roles").ok_or_else(|| missing(&path))?;
            return documents(value, &path, |doc| {
                let (name, db) = identity(doc, &path, "role")?;
                let text = |s: &[u8]| {
                    std::str::from_utf8(s)
                        .map(str::to_owned)
                        .map_err(|_| Error::bad_value("Invalid UTF-8 in session role"))
                };
                self.roles.insert(Name {
                    name: text(name)?,
                    db: text(db)?,
                });
                Ok(())
            });
        }
        let mut uid = None;
        let mut session = None;
        for (key, value) in entry {
            let prefix = format!("{path}.{key}");
            match key.as_str() {
                Some("uid" | "lsid") if matches!(value, Bson::Null | Bson::Undefined) => {}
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
                    match value.as_document().and_then(|d| d.get("uid")) {
                        None => self.implicit_owner = true,
                        Some(Bson::Null | Bson::Undefined) => {
                            return Err(missing(&format!("{prefix}.uid")));
                        }
                        _ => {}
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
                _ => return Err(unknown(path, key)),
            }
        }
        if let Some(uid) = uid {
            self.users.insert(uid);
        } else if let Some(id) = session {
            self.sessions.insert(id);
        }
        Ok(())
    }

    pub fn resolve_roles(&mut self, store: &Store, worker: &mut Worker) -> Result<()> {
        if !self.roles.is_empty() {
            self.users
                .extend(crate::authorization::access::session_role_owners(
                    store,
                    worker,
                    &self.roles,
                )?);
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

    fn owned(user: &str, db: &str) -> Id {
        let uid = user_uid(&doc! {"user":user, "db":db}, "test").unwrap();
        let key = Binary {
            subtype: BinarySubtype::Generic,
            bytes: uid.to_vec(),
        };
        let uuid = Binary {
            subtype: BinarySubtype::Uuid,
            bytes: vec![7; 16],
        };
        Id::parse_at(&Bson::Document(doc! {"id": uuid, "uid": key}), "lsid").unwrap()
    }

    #[test]
    fn session_owner_patterns_do_not_expand_when_unmatched() {
        let parse = |items: Vec<Bson>| {
            Targets::parse("killAllSessionsByPattern", Some(&Bson::Array(items)))
        };
        let selected = owned("editor", "a");
        let other_db = owned("editor", "b");
        let other_user = owned("reviewer", "a");
        let by_user = parse(vec![doc! {"users":[{"user":"editor","db":"a"}]}.into()]).unwrap();
        assert!(by_user.matches(&selected));
        assert!(!by_user.matches(&other_db));
        assert!(!by_user.matches(&other_user));
        for entry in [
            doc! {"users":[]},
            doc! {"roles":[]},
            doc! {"roles":[{"role":"none","db":"a"}]},
        ] {
            let unmatched = parse(vec![entry.into()]).unwrap();
            assert!(!unmatched.matches(&selected));
            assert!(!unmatched.matches(&other_db));
        }
        assert!(parse(vec![doc! {"roles":[], "users":[]}.into()]).is_err());
        assert!(parse(vec![]).unwrap().matches(&selected));
    }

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
