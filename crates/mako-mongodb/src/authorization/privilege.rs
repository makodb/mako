//! Canonical resources and action sets. Action ordinals follow the pinned
//! server's rolesInfo response, including non-alphabetic entries.
use super::*;
use std::{collections::BTreeSet, sync::LazyLock};

static ACTIONS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| include_str!("actions.txt").lines().collect());

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Resource {
    Any,
    Cluster,
    Namespace {
        db: String,
        collection: String,
    },
    Buckets {
        db: Option<String>,
        collection: String,
    },
}

impl Resource {
    pub(super) fn in_database(&self, name: &str) -> bool {
        matches!(self,Self::Namespace{db,..} if db==name)
    }
    pub(super) fn document(&self) -> Document {
        match self {
            Self::Any => doc! {"anyResource":true},
            Self::Cluster => doc! {"cluster":true},
            Self::Namespace { db, collection } => doc! {"db":db,"collection":collection},
            Self::Buckets { db, collection } => {
                let mut d = Document::new();
                if let Some(n) = db {
                    d.insert("db", n);
                }
                d.insert("system_buckets", collection);
                d
            }
        }
    }
    fn parse(doc: &Document, path: &str) -> Result<Self> {
        let (mut cluster, mut any, mut db, mut collection, mut buckets) =
            (None, None, None, None, None);
        for (name, value) in doc {
            if null(value) {
                continue;
            }
            let field = || format!("{path}.{name}");
            let boolean = || {
                crate::write_concern::safe_bool(&field(), value, "bool, long, decimal, double, int")
            };
            let string = || {
                value
                    .as_str()
                    .ok_or_else(|| wrong_type(&field(), value, "string"))
            };
            match name.as_str() {
                Some("cluster") => cluster = boolean()?,
                Some("anyResource") => any = boolean()?,
                Some("db") => db = Some(string()?),
                Some("collection") => collection = Some(string()?),
                Some("system_buckets") => buckets = Some(string()?),
                _ => (),
            }
        }
        let conflict = |value: &str, key: &str| {
            Error::bad_value(format!(
                "resource: {{{value}}} conflicts with resource type '{key}'"
            ))
        };
        for (flag, label, resource) in [
            (cluster, "cluster", Self::Cluster),
            (any, "anyResource", Self::Any),
        ] {
            if let Some(on) = flag {
                if !on {
                    return Err(Error::bad_value(format!(
                        "resource: {{{label}: false}} must be true"
                    )));
                }
                for (present, k) in [
                    (label == "cluster" && any.is_some(), "anyResource"),
                    (db.is_some(), "db"),
                    (collection.is_some(), "collection"),
                    (buckets.is_some(), "system_buckets"),
                ] {
                    if present {
                        return Err(conflict(&format!("{label}: true"), k));
                    }
                }
                return Ok(resource);
            }
        }
        if let Some(name) = collection {
            if buckets.is_some() {
                return Err(conflict("collection: '...'", "system_buckets"));
            }
            let db = db.ok_or_else(|| {
                Error::bad_value("resource {collection: '...'} must include 'db' field as well")
            })?;
            if name.contains(['\0', '$']) || name.starts_with('.') {
                return Err(Error::bad_value(format!(
                    "'{name}' is not a valid collection name"
                )));
            }
            return Ok(Self::Namespace {
                db: db.into(),
                collection: name.into(),
            });
        }
        if let Some(name) = buckets {
            return Ok(Self::Buckets {
                db: db.map(String::from),
                collection: name.into(),
            });
        }
        Err(Error::bad_value(
            "resource pattern must contain 'collection' or 'systemBuckets' specifier",
        ))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Grant {
    pub resource: Resource,
    actions: BTreeSet<usize>,
}

impl Grant {
    pub(super) fn allows(&self, action: &str) -> bool {
        self.actions
            .iter()
            .any(|rank| ACTIONS.get(*rank) == Some(&action))
    }

    fn new(resource: Resource, actions: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Self> {
        let mut set = BTreeSet::new();
        let mut invalid = Vec::new();
        for action in actions {
            let name = action.as_ref();
            if name == "anyAction" {
                // The wildcard is itself a bit. Restoring the last revoked
                // action does not recreate that bit.
                set.extend(0..=ACTIONS.len());
            } else if let Some(rank) = ACTIONS.iter().position(|a| *a == name) {
                set.insert(rank);
            } else {
                invalid.push(format!("'{name}'"));
            }
        }
        if !invalid.is_empty() {
            return Err(Error::bad_value(format!(
                "Unknown action type{} in privilege set: {}",
                if invalid.len() > 1 { "s" } else { "" },
                invalid.join(", ")
            )));
        }
        if set.is_empty() {
            return Err(Error::bad_value(
                "'actions' field of privilege resource must not be empty",
            ));
        }
        Ok(Self {
            resource,
            actions: set,
        })
    }

    pub(super) fn document(&self) -> Document {
        let actions = if self.actions.contains(&ACTIONS.len()) {
            vec!["anyAction"]
        } else {
            self.actions.iter().map(|i| ACTIONS[*i]).collect()
        };
        doc! {"resource":self.resource.document(),"actions":actions}
    }

    pub(super) fn parse(values: &[Bson], path: &str) -> Result<Vec<Self>> {
        let mut grants = Vec::new();
        for (index, value) in values.iter().enumerate() {
            if null(value) {
                continue;
            }
            let d = value
                .as_document()
                .ok_or_else(|| wrong_type(&format!("{path}.{index}"), value, "object"))?;
            let mut actions = None;
            let mut resource = None;
            for (key, value) in d {
                if null(value) {
                    continue;
                }
                match key.as_str() {
                    Some("resource") => {
                        let path = format!("{path}.resource");
                        resource = Some(Resource::parse(
                            value
                                .as_document()
                                .ok_or_else(|| wrong_type(&path, value, "object"))?,
                            &path,
                        )?);
                    }
                    Some("actions") => {
                        actions = Some(name::string_list(value, &format!("{path}.actions"))?)
                    }
                    _ => (),
                }
            }
            let actions = actions.ok_or_else(|| missing(&format!("{path}.actions")))?;
            let resource = resource.ok_or_else(|| missing(&format!("{path}.resource")))?;
            grants.push(Self::new(resource, actions)?);
        }
        Ok(grants)
    }
}

pub(super) fn combine(grants: &mut Vec<Grant>, changes: &[Grant], revoke: bool) {
    for change in changes {
        if let Some(existing) = grants
            .iter_mut()
            .find(|grant| grant.resource == change.resource)
        {
            if revoke {
                existing.actions.remove(&ACTIONS.len());
                existing.actions.retain(|a| !change.actions.contains(a));
            } else {
                existing.actions.extend(&change.actions);
            }
        } else if !revoke {
            grants.push(change.clone());
        }
    }
    grants.retain(|grant| !grant.actions.is_empty());
}

pub(super) fn docs(grants: &[Grant]) -> Vec<Document> {
    grants.iter().map(Grant::document).collect()
}

type Builtins = BTreeMap<(&'static str, &'static str), Vec<Grant>>;
static BUILTINS: LazyLock<Builtins> = LazyLock::new(|| {
    let mut all = Builtins::new();
    for line in include_str!("builtin_roles.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let mut fields = line.split('\t');
        let scope = fields.next().unwrap();
        let role = fields.next().unwrap();
        let resource = match fields.next().unwrap() {
            "anyResource" => Resource::Any,
            "cluster" => Resource::Cluster,
            "system_buckets" => Resource::Buckets {
                db: None,
                collection: String::new(),
            },
            ns => {
                let (db, collection) = ns.split_once('.').expect("namespace");
                Resource::Namespace {
                    db: db.into(),
                    collection: collection.into(),
                }
            }
        };
        let actions = fields.next().unwrap().split(',');
        let grant = Grant::new(resource, actions).expect("known built-in actions");
        all.entry((scope, role)).or_default().push(grant);
    }
    all
});

pub(super) fn builtin_names(db: &str) -> impl Iterator<Item = Name> + '_ {
    BUILTINS
        .keys()
        .filter(move |(scope, _)| *scope == "database" || db == "admin")
        .map(|(_, n)| Name::new(db, n))
}

fn definition(name: &Name) -> Option<&Vec<Grant>> {
    let key = name.name.as_str();
    BUILTINS.get(&("database", key)).or_else(|| {
        if name.db == "admin" {
            BUILTINS.get(&("admin", key))
        } else {
            None
        }
    })
}

pub(super) fn is_builtin(name: &Name) -> bool {
    definition(name).is_some()
}

pub(super) fn builtin(name: &Name) -> Option<Vec<Grant>> {
    let mut permissions = definition(name)?.clone();
    for grant in &mut permissions {
        if let Resource::Namespace { db, .. } = &mut grant.resource {
            if db == "$db" {
                db.clone_from(&name.db);
            }
        }
    }
    Some(permissions)
}
