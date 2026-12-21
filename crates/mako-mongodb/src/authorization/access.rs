//! Command authorization is evaluated once per operation using a coherent
//! catalog snapshot. Scopes also cover lazy getMore processing and metadata
//! reads. Background maintenance and the default development mode have no
//! command scope.
use super::{graph::Inherited, privilege::Resource, *};
use bson::Binary;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

#[cfg(test)]
#[path = "access_tests.rs"]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Owner {
    pub name: Name,
    pub id: Binary,
    pub uid: [u8; 32],
}

impl Owner {
    fn digest(name: &Name) -> [u8; 32] {
        Sha256::digest(name.to_string()).into()
    }

    pub(super) fn new(login: &identity::Login) -> Self {
        Self {
            name: login.name.clone(),
            id: login.id.clone(),
            uid: Self::digest(&login.name),
        }
    }
}

/// Resolve direct assignments in one snapshot, before interrupting any
/// sessions or acquiring the cursor registry lock.
pub(crate) fn session_role_owners(
    store: &Store,
    worker: &mut Worker,
    roles: &BTreeSet<Name>,
) -> Result<BTreeSet<[u8; 32]>> {
    store.read_transaction(worker, |tx| {
        let mut owners = BTreeSet::new();
        tx.visit_users(|doc| {
            if users::direct(&doc)?.iter().any(|role| roles.contains(role)) {
                owners.insert(Owner::digest(&users::identity(&doc)?));
            }
            Ok(())
        })?;
        Ok(owners)
    })
}

#[derive(Default)]
pub(super) struct Access {
    pub owner: Option<Owner>,
    pub inherited: Inherited,
    pub localhost: bool,
    filter_databases: bool,
    filter_collections: bool,
}

thread_local! {
    static ACTIVE:RefCell<Option<Rc<Access>>>=const {RefCell::new(None)};
}

pub(crate) struct Scope(Option<Rc<Access>>);

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0.take());
    }
}

pub(crate) fn denied(message: impl Into<String>) -> Error {
    Error::new(13, "Unauthorized", message)
}

pub(crate) fn denied_command(db: &str, name: &str) -> Error {
    // Do not copy request bodies or arbitrary client data into errors.
    denied(format!("not authorized on {db} to execute command {name}"))
}

impl Resource {
    pub(super) fn matches_db(&self, database: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Cluster => false,
            Self::Namespace { db, collection } => {
                db == database
                    || (db.is_empty()
                        && (!collection.is_empty() || !matches!(database, "config" | "local")))
            }
            Self::Buckets { db, .. } => db.as_deref().is_none_or(|v| v.is_empty() || v == database),
        }
    }

    fn matches_namespace(&self, database: &str, target: &str) -> bool {
        if !self.matches_db(database) {
            return false;
        }
        match self {
            Self::Any => true,
            Self::Cluster => false,
            Self::Namespace { collection, .. } => {
                if collection.is_empty() {
                    !target.starts_with("system.")
                } else {
                    collection == target
                }
            }
            Self::Buckets { collection, .. } => target
                .strip_prefix("system.buckets.")
                .is_some_and(|name| collection.is_empty() || collection == name),
        }
    }
}

impl Access {
    pub fn ns(&self, db: &str, collection: &str, action: &str) -> bool {
        self.inherited
            .grants
            .iter()
            .any(|g| g.resource.matches_namespace(db, collection) && g.allows(action))
    }

    pub fn database(&self, db: &str, action: &str) -> bool {
        self.ns(db, "", action)
    }

    pub fn cluster(&self, action: &str) -> bool {
        self.inherited
            .grants
            .iter()
            .any(|g| matches!(g.resource, Resource::Cluster | Resource::Any) && g.allows(action))
    }

    pub fn requirement(&self, db: &str, collection: &str, action: &str) -> bool {
        !collection.is_empty() && self.ns(db, collection, action)
    }

    pub fn user(&self) -> Option<&Name> {
        self.owner.as_ref().map(|o| &o.name)
    }

    pub fn enter(mut self, command: &Document, name: &str, raw: Option<&[u8]>) -> Result<Scope> {
        let db = command.get_str("$db").unwrap_or("admin");
        let public = matches!(
            name,
            "hello"
                | "isMaster"
                | "ismaster"
                | "ping"
                | "buildInfo"
                | "buildinfo"
                | "connectionStatus"
                | "listCommands"
                | "waitForFailPoint"
                | "saslStart"
                | "saslContinue"
                | "authenticate"
        );
        if !public {
            if crate::router::active() {
                crate::router::check_name(name)?;
            } else if !crate::command_catalog::contains(name.as_bytes())
                && !matches!(
                    name,
                    "findandmodify" | "deleteIndexes" | "refreshLogicalSessionCacheNow"
                )
            {
                return Err(Error::new(
                    59,
                    "CommandNotFound",
                    format!("no such command: '{name}'"),
                ));
            }
            if name == "getShardVersion" {
                crate::router::version::shard_name(&command[name])?;
            }
            if self.owner.is_none() && !self.localhost {
                return Err(denied(format!("Command {name} requires authentication")));
            }
            // The wire decoder also retains ordered fields for certain
            // commands. Refuse ambiguous names anywhere in these requests
            // before a second parser can interpret the other occurrence.
            if let Some(data) = raw {
                unambiguous(data)?;
            }
            // Ordinary writes use the validated statement flags after
            // batch parsing. Explain independently checks its nested command.
            let parsed_write =
                self.owner.is_some() && matches!(name, "insert" | "update" | "delete");
            if !parsed_write && !self.allows(command, name, db) {
                return Err(denied_command(db, name));
            }
            self.filter_databases = name == "listDatabases"
                && (!self.cluster("listDatabases")
                    || command.get_bool("authorizedDatabases") == Ok(true));
            self.filter_collections =
                name == "listCollections" && !self.database(db, "listCollections");
        }
        Ok(Scope(ACTIVE.replace(Some(Rc::new(self)))))
    }
}

fn unambiguous(bytes: &[u8]) -> Result<()> {
    use bson::{RawBsonRef, RawDocument};
    let invalid = |_| denied("invalid command BSON");
    let mut stack = vec![RawDocument::from_bytes(bytes).map_err(invalid)?];
    while let Some(doc) = stack.pop() {
        let mut seen = HashSet::new();
        for entry in doc {
            let (key, value) = entry.map_err(invalid)?;
            if !seen.insert(key) {
                return Err(denied("duplicate fields cannot be authorized"));
            }
            match value {
                RawBsonRef::Document(d) => stack.push(d),
                RawBsonRef::Array(items) => {
                    stack.push(RawDocument::from_bytes(items.as_bytes()).map_err(invalid)?)
                }
                _ => (),
            }
        }
    }
    Ok(())
}

pub(super) fn permitted(check: impl FnOnce(&Access) -> bool) -> bool {
    ACTIVE.with_borrow(|active| active.as_deref().is_none_or(check))
}

// An unprivileged client also observes the barrier in development mode.
// Only an explicit authorization grant exempts the current operation.
pub(crate) fn bypass_write_block() -> bool {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .is_some_and(|a| a.cluster("bypassWriteBlockingMode"))
    })
}

pub(crate) fn check_restore(db: &str, action: &str, command: &Document) -> Result<()> {
    if permitted(|a| a.allows(command, action, db)) {
        Ok(())
    } else {
        Err(denied_command(db, "applyOps"))
    }
}

pub(crate) fn check_write(
    command: &str,
    db: &str,
    coll: &str,
    kind: &str,
    upsert: bool,
    bypass: bool,
) -> Result<()> {
    if permitted(|a| a.write(db, coll, kind, upsert, bypass)) {
        Ok(())
    } else {
        Err(denied_command(db, command))
    }
}

pub(crate) fn owner() -> Option<Owner> {
    ACTIVE.with_borrow(|active| active.as_ref().and_then(|a| a.owner.clone()))
}

pub(crate) fn may_observe(target: Option<&Owner>, all_users: bool) -> bool {
    permitted(|a| {
        (all_users && a.cluster("inprog")) || (target.is_some() && target == a.owner.as_ref())
    })
}

pub(crate) fn uid() -> [u8; 32] {
    ACTIVE
        .with_borrow(|active| {
            active
                .as_ref()
                .and_then(|a| a.owner.as_ref().map(|user| user.uid))
        })
        .unwrap_or_else(|| Sha256::digest([]).into())
}

pub(crate) fn check_session(supplied: &[u8; 32]) -> Result<()> {
    if permitted(|a| a.cluster("impersonate")) || supplied == &uid() {
        Ok(())
    } else {
        Err(denied(
            "Unauthorized to set user digest in LogicalSessionId",
        ))
    }
}

pub(crate) fn own_session(uid: &[u8; 32]) -> bool {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .is_none_or(|a| a.owner.as_ref().is_some_and(|o| &o.uid == uid))
    })
}

pub(crate) fn can_list_sessions() -> bool {
    ACTIVE.with_borrow(|active| active.as_ref().is_none_or(|a| a.cluster("listSessions")))
}

pub(crate) fn may_see_database(db: &str) -> bool {
    ACTIVE.with_borrow(|active| {
        active.as_ref().is_none_or(|a| {
            !a.filter_databases || a.inherited.grants.iter().any(|g| g.resource.matches_db(db))
        })
    })
}

pub(crate) fn may_see_collection(db: &str, name: &str) -> bool {
    ACTIVE.with_borrow(|active| {
        active.as_ref().is_none_or(|a| {
            !a.filter_collections
                || a.inherited
                    .grants
                    .iter()
                    .any(|g| g.resource.matches_namespace(db, name))
        })
    })
}

pub(crate) fn ensure_bootstrap(tx: &mut DocumentTransaction<'_>) -> Result<()> {
    if ACTIVE.with_borrow(|active| active.as_ref().is_some_and(|a| a.localhost))
        && tx.has_authorization_records()?
    {
        return Err(denied("Localhost exception no longer applies"));
    }
    Ok(())
}

// A listCollections snapshot can already contain authorized names by the
// time getMore runs. Remember which resources made those names visible.
#[derive(Clone)]
pub(crate) struct Catalog(Option<std::sync::Arc<[Resource]>>);

impl Catalog {
    pub fn capture() -> Self {
        Self(ACTIVE.with_borrow(|active| {
            let access = active.as_ref().filter(|a| a.filter_collections)?;
            Some(
                access
                    .inherited
                    .grants
                    .iter()
                    .map(|g| g.resource.clone())
                    .collect(),
            )
        }))
    }

    fn still_visible(&self, access: &Access, db: &str) -> bool {
        if access.database(db, "listCollections") {
            return true;
        }
        self.0.as_ref().is_some_and(|previous| {
            let current: std::collections::BTreeSet<_> = access
                .inherited
                .grants
                .iter()
                .map(|g| &g.resource)
                .collect();
            previous
                .iter()
                .filter(|r| r.matches_db(db))
                .all(|r| current.contains(r))
        })
    }
}

pub(crate) fn continuation(
    owner: Option<&Owner>,
    original: &Document,
    catalog: &Catalog,
) -> Result<()> {
    let ok = ACTIVE.with_borrow(|active| {
        active.as_ref().is_none_or(|a| {
            if a.owner.is_none() || owner != a.owner.as_ref() {
                return false;
            }
            let (Ok(name), Ok(db)) = (
                crate::command::command_name(original),
                original.get_str("$db"),
            ) else {
                return false;
            };
            if name == "listCollections" && !catalog.still_visible(a, db) {
                return false;
            }
            if name == "aggregate" && !crate::session_listing::authorized(original) {
                return false;
            }
            a.allows(original, name, db)
        })
    });
    if ok {
        Ok(())
    } else {
        Err(denied("not authorized to access cursor"))
    }
}

pub(crate) fn may_kill(owner: Option<&Owner>, db: &str, collection: &str) -> bool {
    ACTIVE.with_borrow(|active| {
        active.as_ref().is_none_or(|a| {
            a.owner.is_some()
                && (owner == a.owner.as_ref()
                    || a.cluster("killAnyCursor")
                    || a.ns(db, collection, "killAnyCursor"))
        })
    })
}
