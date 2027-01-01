//! Quorum values are parsed at IDL field order, even on a standalone.
//! Standalone builds have no voting members or adjustable quorum.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Fields,
    request_metadata,
    storage::{Store, Worker},
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

pub(crate) const HELP: &str = "Resets the commitQuorum for the given index builds in a collection. Usage:\n{\n    setIndexCommitQuorum: <string> collection name,\n    indexNames: array<string> list of index names,\n    commitQuorum: <string|number|object> option to define the required quorum for\n                  the index builds to commit\n}\nThis command is useful if the commitQuorum of an active index build is no longer possible or desirable (replica set membership has changed), or potential secondary replication lag has become a greater concern";

#[derive(Clone, Copy)]
pub(crate) enum Quorum<'a> {
    Mode(&'a [u8]),
    Members(i64),
}

impl<'a> Quorum<'a> {
    pub(crate) fn parse(value: &'a Bson, creating: bool) -> Result<Self> {
        if let Bson::String(_) | Bson::RawString(_) = value {
            return Ok(Self::Mode(value.as_string_bytes().unwrap()));
        }
        // BSON numberLong truncates doubles and rounds decimal ties to even.
        if let Some(nodes) = crate::key::numeric_i64(value)? {
            return Ok(Self::Members(nodes));
        }
        let (path, types) = if creating {
            (
                "createIndexes.commitQuorum",
                "double, string, long, int, decimal",
            )
        } else {
            (
                "setIndexCommitQuorum.commitQuorum",
                "double, long, decimal, int, string",
            )
        };
        Err(wrong_types(path, value, types))
    }

    pub(crate) fn validate(self) -> Result<()> {
        match self {
            Self::Mode([]) => Err(Error::new(
                9,
                "FailedToParse",
                "commitQuorum can't be an empty string",
            )),
            Self::Members(n) if !(0..=50).contains(&n) => Err(Error::new(
                9,
                "FailedToParse",
                "commitQuorum has to be a non-negative number and not greater than 50",
            )),
            _ => Ok(()),
        }
    }
}

fn options(fields: &Fields<'_>) -> Result<(Vec<Vec<u8>>, Bson)> {
    let mut seen = HashSet::new();
    let mut quorum = None;
    let mut provided = None;
    for field in &fields.0[1..] {
        match field.name.as_str() {
            Some("commitQuorum" | "indexNames") if field.is_null() => continue,
            Some("commitQuorum") => {
                let setting = Quorum::parse(&field.value, false)?;
                field.check_duplicate(&mut seen, "setIndexCommitQuorum")?;
                setting.validate()?;
                quorum = Some(match setting {
                    Quorum::Mode(_) => field.value.as_ref().clone(),
                    Quorum::Members(value) => Bson::Int32(value as i32),
                });
            }
            Some("indexNames") => {
                let names = field.value.as_array().ok_or_else(|| {
                    wrong_type("setIndexCommitQuorum.indexNames", &field.value, "array")
                })?;
                field.check_duplicate(&mut seen, "setIndexCommitQuorum")?;
                let mut requested = Vec::new();
                for (i, value) in names.iter().enumerate() {
                    match value {
                        Bson::Null | Bson::Undefined => continue,
                        Bson::String(_) | Bson::RawString(_) => {
                            requested.push(value.as_string_bytes().unwrap().to_vec());
                        }
                        _ => {
                            return Err(wrong_type(
                                &format!("setIndexCommitQuorum.indexNames.{i}"),
                                value,
                                "string",
                            ))
                        }
                    }
                }
                provided = Some(requested);
            }
            Some(k) if request_metadata::FIELDS.contains(&k) => continue,
            _ => return Err(unknown("setIndexCommitQuorum", &field.name)),
        }
    }
    let quorum = quorum.ok_or_else(|| missing("setIndexCommitQuorum.commitQuorum"))?;
    let names = provided.ok_or_else(|| missing("setIndexCommitQuorum.indexNames"))?;
    Ok((names, quorum))
}

pub(crate) fn execute(
    store: &Store,
    worker: &mut Worker,
    command: &Document,
    raw: Option<&[u8]>,
) -> Result<Document> {
    // The typed command reads only the body of the OP_MSG request.
    let request = Request::parse(command, raw, "setIndexCommitQuorum", false)?;
    let (names, quorum) = options(&request.fields)?;
    let (database, collection) = request.collection()?;
    if request.help_requested()? {
        return Ok(doc! {"help":format!("help for: setIndexCommitQuorum {HELP}"),"ok":1.0});
    }
    crate::operation::set_deadline(request.check_options(false, true)?);
    let namespace = format!("{database}.{collection}");
    if names.is_empty() {
        return Err(Error::new(27, "IndexNotFound", format!("Cannot set a new commit quorum on an index build in collection '{namespace}' without providing any indexes.")));
    }
    if collection == "system.views" {
        return Err(Error::new(
            51070,
            "Location51070",
            "Modifications to system.views must take an exclusive lock",
        ));
    }
    if let Some(node) = store.replica.get() {
        node.index_quorum(database, Some(&quorum))?;
    }
    store.transaction(worker, |tx| {
        if let Some(node) = store.replica.get() {
            node.check_writable_term()?;
            node.check_user_write()?;
        }
        tx.change_index_quorum(database, collection, &names, &quorum)
    })?;
    Ok(doc! {"ok": 1.0})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quorum_changes_distinguish_absent_namespaces_from_absent_builds() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.create_collection("inventory", "aisles")
            })
            .unwrap();
        let mut change = |collection: &str| {
            let cmd = doc! {"setIndexCommitQuorum":collection, "indexNames":["shelf","sku"],
            "commitQuorum":"majority", "$db":"inventory"};
            execute(&store, &mut worker, &cmd, None).unwrap_err()
        };
        for missing in ["storage.$bin", &"shelf".repeat(60)] {
            assert_eq!(change(missing).code, 26);
        }
        assert_eq!(change(".aisles").code, 73);
        let absent = change("aisles");
        assert_eq!(absent.code, 27);
        assert_eq!(absent.message, b"Cannot find an index build on collection 'inventory.aisles' with the provided index names");
    }
}
