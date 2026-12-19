//! Authentication and access checks over a transactional private catalog.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    request_metadata,
    storage::{DocumentTransaction, Store, Worker},
};
use bson::{doc, Bson, Document};
use std::collections::{BTreeMap, HashSet};

pub(crate) mod access;
mod credentials;
mod exchange;
mod graph;
mod identity;
mod management;
mod name;
pub(crate) mod pipeline;
mod policy;
mod privilege;
mod sasl;
mod scram;
#[cfg(test)]
mod tests;
mod users;
pub(crate) use exchange::AUTH_COMMANDS;
use graph::Graph;
use name::role_array;
pub(crate) use name::Name;
use privilege::Grant;
pub(crate) use sasl::Connection;

#[derive(Clone, Copy, Default)]
pub(crate) struct Config {
    pub enabled: bool,
    pub localhost: bool,
}

pub(crate) const COMMANDS: &[&str] = &[
    "createRole",
    "dropAllRolesFromDatabase",
    "dropRole",
    "grantPrivilegesToRole",
    "grantRolesToRole",
    "invalidateUserCache",
    "revokePrivilegesFromRole",
    "revokeRolesFromRole",
    "rolesInfo",
    "updateRole",
    "createUser",
    "dropAllUsersFromDatabase",
    "dropUser",
    "grantRolesToUser",
    "revokeRolesFromUser",
    "updateUser",
    "usersInfo",
];

pub(crate) fn descriptor(name: &str) -> Document {
    if AUTH_COMMANDS.contains(&name) {
        return exchange::descriptor(name);
    }
    let mut info = doc! {"help":"no help defined","requiresAuth":true,"secondaryOk":name=="invalidateUserCache","adminOnly":false};
    if matches!(name, "rolesInfo" | "usersInfo") {
        info.insert("secondaryOverrideOk", true);
    }
    info.insert("apiVersions", Bson::Array(Vec::new()));
    info.insert("deprecatedApiVersions", Bson::Array(Vec::new()));
    info
}

fn null(v: &Bson) -> bool {
    matches!(v, Bson::Null | Bson::Undefined)
}

fn flag(v: &Bson, path: &str) -> Result<bool> {
    Ok(
        crate::write_concern::safe_bool(path, v, "long, double, int, bool, decimal")?
            .unwrap_or(false),
    )
}

#[derive(Default)]
struct Info {
    names: Option<Vec<Name>>,
    privileges: bool,
    restrictions: bool,
    fragment: bool,
    builtins: bool,
}

impl Info {
    fn select(&mut self, value: &Bson, db: &str) -> Result<()> {
        if crate::key::numeric_i64(value)? == Some(1) {
            return Ok(());
        }
        let elements = value
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(value));
        self.names = Some(
            elements
                .iter()
                .map(|v| Name::parse(v, db, "role", "RoleName"))
                .collect::<Result<_>>()?,
        );
        Ok(())
    }

    fn show(&mut self, v: &Bson) -> Result<()> {
        if v.as_str() == Some("asUserFragment") {
            self.fragment = true;
        } else if v.as_bool().is_some() || crate::compare::rank(v) == 10 {
            self.privileges = flag(v, "rolesInfo.showPrivileges")?;
        } else {
            let mut msg=b"Failed to parse 'showPrivileges'. 'showPrivileges' should either be a boolean or the string 'asUserFragment', given: showPrivileges: ".to_vec();
            crate::bson_diagnostic::value(&mut msg, v)?;
            return Err(Error::from_bytes(2, "BadValue", msg));
        }
        Ok(())
    }
}

struct Change {
    name: Name,
    roles: Option<Vec<Name>>,
    grants: Option<Vec<Grant>>,
    restrictions: Option<Vec<Document>>,
}

fn named_target(req: &Request<'_>, name: &str) -> Result<String> {
    let path = format!("{name}.{name}");
    let field = &req.fields.0[0];
    if field.is_null() {
        return Err(missing(&path));
    }
    let target = field
        .value
        .as_str()
        .ok_or_else(|| wrong_type(&path, &field.value, "string"))?;
    if target.contains('\0') {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "namespaces cannot have embedded null characters",
        ));
    }
    Ok(target.into())
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    action: &str,
    backend: Option<(&Store, &mut Worker)>,
) -> Result<Document> {
    // These IDL commands ignore unrecognized OP_MSG document sequences.
    let req = Request::parse(command, raw, action, false)?;
    let db = command.get_str("$db").map_err(|_| missing("request.$db"))?;
    if users::COMMANDS.contains(&action) {
        return users::execute(&req, db, action, backend);
    }
    let mut info = Info::default();
    let mut roles = None;
    let mut grants = None;
    let mut restrictions = None;
    let mut seen = HashSet::new();
    let change = matches!(action, "createRole" | "updateRole");
    let linking = matches!(action, "grantRolesToRole" | "revokeRolesFromRole");
    let modifying = matches!(action, "grantPrivilegesToRole" | "revokePrivilegesFromRole");
    let mut semantic = None;
    for f in &req.fields.0[1..] {
        let v = f.value.as_ref();
        let path = || format!("{action}.{}", f.name);
        let array = || v.as_array().ok_or_else(|| wrong_type(&path(), v, "array"));
        match f.name.as_str() {
            Some(key) if request_metadata::FIELDS.contains(&key) => continue,
            Some("roles") if change || linking => {
                if f.is_null() {
                    continue;
                }
                roles = Some(Name::roles(array()?, db)?);
            }
            Some("privileges") if change || modifying => {
                if f.is_null() {
                    continue;
                }
                grants = Some(match Grant::parse(array()?, &path()) {
                    Ok(parsed) => parsed,
                    Err(e) if e.code == 2 => {
                        semantic = Some(e);
                        Vec::new()
                    }
                    Err(e) => return Err(e),
                });
            }
            Some("authenticationRestrictions") if change => {
                if f.is_null() {
                    continue;
                }
                restrictions = Some(name::restrictions(array()?, &path())?);
            }
            Some("showPrivileges") if action == "rolesInfo" => info.show(v)?,
            Some("showBuiltinRoles") if action == "rolesInfo" => info.builtins = flag(v, &path())?,
            Some("showAuthenticationRestrictions") if action == "rolesInfo" => {
                info.restrictions = flag(v, &path())?
            }
            _ => return Err(unknown(action, &f.name)),
        }
        f.check_duplicate(&mut seen, action)?;
    }
    if (action == "createRole" || modifying) && grants.is_none() {
        return Err(missing(&format!("{action}.privileges")));
    }
    if (action == "createRole" || linking) && roles.is_none() {
        return Err(missing(&format!("{action}.roles")));
    }
    let target = match action {
        "rolesInfo" => {
            info.select(&req.fields.0[0].value, db)?;
            String::new()
        }
        "invalidateUserCache" | "dropAllRolesFromDatabase" => String::new(),
        _ => named_target(&req, action)?,
    };
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: {action} no help defined"),"ok":1.0});
    }
    let readonly = matches!(action, "rolesInfo" | "invalidateUserCache");
    crate::operation::set_deadline(req.check_options(false, !readonly)?);
    if let Some(error) = semantic {
        return Err(error);
    }
    if (linking && roles.as_ref().is_some_and(Vec::is_empty))
        || (modifying && grants.as_ref().is_some_and(Vec::is_empty))
    {
        let field = if linking { "roles" } else { "privileges" };
        return Err(Error::bad_value(format!(
            "{action} command requires a non-empty \"{field}\" array"
        )));
    }
    // No cached role documents are retained between requests.
    if action == "invalidateUserCache" {
        return Ok(doc! {"ok":1.0});
    }
    let (store, worker) =
        backend.ok_or_else(|| Error::unsupported("role commands require a document engine"))?;
    if action == "rolesInfo" {
        return store.read_transaction(worker, |tx| Graph::load(tx)?.describe(db, &info));
    }
    let request = Change {
        name: Name::new(db, &target),
        roles,
        grants,
        restrictions,
    };
    store.transaction(worker, |tx| Graph::load(tx)?.apply(tx, action, request))
}
